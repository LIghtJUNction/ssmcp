PREFIX ?= /usr/local
DESTDIR ?=
CARGO ?= cargo
CARGO_TARGET_DIR ?= target

.PHONY: all build check test install
all: build

build:
	$(CARGO) build --locked --release --target-dir "$(CARGO_TARGET_DIR)"

check:
	$(CARGO) fmt -- --check
	$(CARGO) clippy --locked --all-targets -- -D warnings

test:
	$(CARGO) test --locked --target-dir "$(CARGO_TARGET_DIR)"
	$(CARGO) build --locked --bins --target-dir "$(CARGO_TARGET_DIR)"
	python3 tests/https-tunnel.py --bin-dir "$(CARGO_TARGET_DIR)/debug"

install: build
	install -d "$(DESTDIR)$(PREFIX)/bin"
	install -m 0755 "$(CARGO_TARGET_DIR)/release/ssmcp" "$(CARGO_TARGET_DIR)/release/ssmcpd" "$(DESTDIR)$(PREFIX)/bin/"
