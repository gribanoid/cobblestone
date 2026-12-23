.PHONY: help deps desktop desktop-build macos-bundle macos-dmg web web-build tui cli test test-js fmt lint clippy clippy-native clippy-web deny doc ci dx-install

DX_VERSION := 0.7.10

help:
	@echo "Cobblestone commands:"
	@echo "  make deps           Install Rust deps + dioxus CLI"
	@echo "  make desktop        Run the native Dioxus desktop app"
	@echo "  make desktop-build  Build the desktop release with its assets"
	@echo "  make macos-bundle   Build the macOS app with its Dock icon"
	@echo "  make macos-dmg      Build a drag-to-Applications disk image"
	@echo "  make web-build      Build the WASM web UI (required before cb web)"
	@echo "  make web            Run the browser UI on the default port"
	@echo "  make tui            Run the terminal UI"
	@echo "  make cli ARGS='...' Run the cb CLI with arguments"
	@echo "  make test           Run workspace tests"
	@echo "  make fmt            Format Rust crates"
	@echo "  make clippy         Clippy with -D warnings (matches CI)"
	@echo "  make lint           fmt check + clippy"
	@echo "  make deny           cargo-deny (advisories / licenses)"
	@echo "  make doc            rustdoc with -D warnings"
	@echo "  make ci             Local approximation of GitHub CI"

deps: dx-install
	cargo fetch --locked

dx-install:
	@test "$$(dx --version 2>/dev/null | awk '{print $$2}')" = "$(DX_VERSION)" || \
		cargo install dioxus-cli --version '=$(DX_VERSION)' --locked

desktop: dx-install
	dx serve -p cobblestone-desktop --desktop --locked

desktop-build: dx-install
	dx build -p cobblestone-desktop --desktop --release --locked

macos-bundle: dx-install
	dx bundle -p cobblestone-desktop --macos --package-types macos --release --locked --out-dir target/macos

# Seal the complete app bundle, including its resources, before packaging.
macos-dmg: macos-bundle
	@set -eu; \
	sign_identity="$${MACOS_SIGN_IDENTITY:-}"; \
	notary_profile="$${MACOS_NOTARY_PROFILE:-}"; \
	if { [ -n "$$sign_identity" ] && [ -z "$$notary_profile" ]; } || \
	   { [ -z "$$sign_identity" ] && [ -n "$$notary_profile" ]; }; then \
		echo "Set both MACOS_SIGN_IDENTITY and MACOS_NOTARY_PROFILE to build a notarized DMG." >&2; \
		exit 1; \
	fi; \
	staging=$$(mktemp -d); \
	trap 'rm -rf "$$staging"' EXIT; \
	mkdir "$$staging/volume"; \
	app="$$staging/volume/Cobblestone.app"; \
	dmg="$$staging/Cobblestone.dmg"; \
	ditto target/macos/Cobblestone.app "$$app"; \
	if [ -n "$$sign_identity" ]; then \
		codesign --force --options runtime --timestamp --sign "$$sign_identity" "$$app"; \
	else \
		codesign --force --sign - "$$app"; \
	fi; \
	codesign --verify --deep --strict "$$app"; \
	ln -s /Applications "$$staging/volume/Applications"; \
	cp LICENSE NOTICE "$$staging/volume/"; \
	hdiutil create -volname Cobblestone -srcfolder "$$staging/volume" -format UDZO "$$dmg"; \
	if [ -n "$$sign_identity" ]; then \
		codesign --timestamp --sign "$$sign_identity" "$$dmg"; \
		xcrun notarytool submit "$$dmg" --keychain-profile "$$notary_profile" --wait; \
		xcrun stapler staple "$$dmg"; \
		xcrun stapler validate "$$dmg"; \
	fi; \
	mv "$$dmg" "target/macos/cobblestone-macos-$$(uname -m | sed 's/^arm64$$/aarch64/').dmg"

web-build: dx-install
	@set -eu; \
	staging=$$(mktemp -d); \
	trap 'rm -rf "$$staging"' EXIT; \
	dx bundle -p cobblestone-ui --bin cobblestone-web --web --release --locked --debug-symbols=false --out-dir "$$staging"; \
	test -s "$$staging/public/index.html"; \
	rm -rf crates/ui/dist-web; \
	mv "$$staging/public" crates/ui/dist-web; \
	echo "Web UI → crates/ui/dist-web"

web: web-build
	cargo run -p cb --locked -- web

tui:
	cargo run -p cb --locked -- -i

cli:
	cargo run -p cb --locked -- $(ARGS)

test:
	cargo test --workspace --locked
	$(MAKE) test-js

test-js:
	node --test crates/editor/tests/bridge.test.cjs crates/ui/tests/reading.test.cjs

fmt:
	cargo fmt --all

clippy: clippy-native clippy-web

clippy-native:
	cargo clippy --workspace --all-targets --locked -- -D warnings

clippy-web:
	cargo clippy -p cobblestone-ui --features web --target wasm32-unknown-unknown --all-targets --locked -- -D warnings

lint:
	cargo fmt --all -- --check
	$(MAKE) clippy

deny:
	@command -v cargo-deny >/dev/null 2>&1 || cargo install cargo-deny --locked
	cargo deny --all-features --locked check

doc:
	RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --document-private-items --locked

ci: lint test doc
	@echo "CI checks passed (run 'make deny' separately if cargo-deny is installed)"
