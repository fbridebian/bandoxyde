# Commandes de vérification en une ligne : `make check` avant de rendre un travail (voir `CLAUDE.md`).
# Même liste que `CLAUDE.md` ; `make help` les rappelle. Le test de fumée est à part (écran virtuel et D-Bus requis).

.PHONY: help check fmt-check fmt clippy test docs smoke

help:
	@echo "make check   fmt-check + clippy + test + docs (la vérification complète, sans le test de fumée)"
	@echo "make fmt      applique rustfmt"
	@echo "make docs     cohérence doc <-> code, sans compiler (scripts/check-docs.sh)"
	@echo "make smoke    test de fumée de l'interface (compile en debug, puis xvfb-run + dbus-run-session)"

check: fmt-check clippy test docs

fmt-check:
	cargo fmt --check

fmt:
	cargo fmt

clippy:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test

docs:
	bash scripts/check-docs.sh

smoke:
	cargo build
	xvfb-run -a dbus-run-session -- bash scripts/smoke-gui.sh
