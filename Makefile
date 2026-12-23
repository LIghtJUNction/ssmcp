PREFIX ?= /usr/local
DESTDIR ?=
CARGO ?= cargo
CARGO_TARGET_DIR ?= target

.PHONY: all build check test test-cli test-config test-magisk install install-built install-systemd
all: build

build:
	$(CARGO) build --locked --release --target-dir "$(CARGO_TARGET_DIR)"

check:
	$(CARGO) fmt -- --check
	$(CARGO) clippy --locked --all-targets -- -D warnings

test:
	$(CARGO) test --locked --target-dir "$(CARGO_TARGET_DIR)"
	$(CARGO) build --locked --bins --target-dir "$(CARGO_TARGET_DIR)"
	$(MAKE) test-cli
	python3 tests/config-selection.py "$(CARGO_TARGET_DIR)/debug/ssmcp"
	python3 tests/mount-management.py "$(CARGO_TARGET_DIR)/debug/ssmcp"
	python3 tests/plugin-cli.py "$(CARGO_TARGET_DIR)/debug/ssmcp"
	python3 tests/portable-smoke.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/server-trust.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/auth-cli.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/lan-tunnel.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/route-select.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/consumer-profiles.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/https-tunnel.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/upload-file.py
	python3 tests/file-transfer.py --bin-dir "$(CARGO_TARGET_DIR)/debug"
	python3 tests/network-fabric.py --bin-dir "$(CARGO_TARGET_DIR)/debug"

# Isolated public CLI regressions; no services or network fixtures are started.
test-cli:
	$(CARGO) build --locked --bin ssmcp --target-dir "$(CARGO_TARGET_DIR)"
	python3 tests/filesystem-help.py --binary "$(CARGO_TARGET_DIR)/debug/ssmcp"

# Offline configuration gate; uses only synthetic paths and local fixtures.
test-config:
	$(CARGO) build --locked --bin ssmcp --target-dir "$(CARGO_TARGET_DIR)"
	$(CARGO) test --locked --lib --target-dir "$(CARGO_TARGET_DIR)" config::sources::tests
	$(CARGO) test --locked --lib --target-dir "$(CARGO_TARGET_DIR)" config::commands::tests::system_selection_requires_main_or_enabled_fragments
	python3 tests/config-selection.py "$(CARGO_TARGET_DIR)/debug/ssmcp"
	python3 tests/mount-management.py "$(CARGO_TARGET_DIR)/debug/ssmcp"
	python3 tests/plugin-cli.py "$(CARGO_TARGET_DIR)/debug/ssmcp"

# Linux host gate for the same Action router compiled into the Android module.
test-magisk:
	$(CARGO) test --locked --lib --target-dir "$(CARGO_TARGET_DIR)" client::android::
	python3 tests/magisk-startup.py
	python3 tests/magisk-app.py
	node tests/magisk-menu.js
	python3 tests/magisk-trust.py --cargo "$(CARGO)" --target-dir "$(CARGO_TARGET_DIR)"

install: build
	$(MAKE) install-built

install-built:
	install -d "$(DESTDIR)$(PREFIX)/bin"
	install -m 0755 "$(CARGO_TARGET_DIR)/release/ssmcp" "$(CARGO_TARGET_DIR)/release/ssmcpd" "$(DESTDIR)$(PREFIX)/bin/"

install-systemd:
	install -Dm644 packaging/systemd/ssmcpd.service "$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcpd.service"
	install -Dm644 packaging/systemd/system/ssmcp.service "$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcp.service"
	install -Dm644 packaging/systemd/user/ssmcp.service "$(DESTDIR)$(PREFIX)/lib/systemd/user/ssmcp.service"
	install -Dm644 packaging/systemd/system/ssmcp@.service "$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcp@.service"
	install -Dm644 packaging/systemd/user/ssmcp@.service "$(DESTDIR)$(PREFIX)/lib/systemd/user/ssmcp@.service"
	sed -i -e 's|^ExecStart=/usr/bin/|ExecStart=$(PREFIX)/bin/|' \
		-e 's|^ExecStartPre=+/usr/bin/|ExecStartPre=+$(PREFIX)/bin/|' \
		"$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcp.service" \
		"$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcpd.service" \
		"$(DESTDIR)$(PREFIX)/lib/systemd/user/ssmcp.service" \
		"$(DESTDIR)$(PREFIX)/lib/systemd/system/ssmcp@.service" \
		"$(DESTDIR)$(PREFIX)/lib/systemd/user/ssmcp@.service"
