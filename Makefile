# One-line verification commands: `make check` before handing in any work (see `CLAUDE.md`).
# Same list as `CLAUDE.md`; `make help` recalls them. The smoke test is separate (virtual screen and D-Bus required).

.PHONY: help check version fmt-check fmt clippy test docs smoke

help:
	@echo "make check   version + fmt-check + clippy + test + docs (the complete verification, without the smoke test)"
	@echo "make version  tag <-> version consistency, without compiling (scripts/check-version.sh)"
	@echo "make fmt      apply rustfmt"
	@echo "make docs     doc <-> code consistency, without compiling (scripts/check-docs.sh)"
	@echo "make smoke    GUI smoke test (builds in debug, then xvfb-run + dbus-run-session)"

check: version fmt-check clippy test docs

version:
	bash scripts/check-version.sh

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
