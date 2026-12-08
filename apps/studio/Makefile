# One-command start for the studio desktop app.
#
#   cd apps/studio && make dev        (or: make -C apps/studio dev)
#
# Serves the Leptos frontend with Trunk on http://localhost:1420, then runs the
# debug Tauri shell, which loads that URL through `devUrl`. Closing the window
# or Ctrl-C stops both. The Tauri CLI is not needed; README.md keeps
# `cargo tauri dev` as the option when it is installed.

SHELL := /bin/bash
PORT := 1420

.PHONY: dev
dev:
	@command -v trunk >/dev/null 2>&1 || { echo "trunk not found; install with: cargo install trunk --version =0.21.14 --locked" >&2; exit 1; }
	@if lsof -nP -iTCP:$(PORT) -sTCP:LISTEN >/dev/null 2>&1; then echo "port $(PORT) is already in use; stop that server first" >&2; exit 1; fi
	@set -euo pipefail; \
	cd "$(CURDIR)/studio-app"; \
	trunk serve & \
	trunk_pid=$$!; \
	cleanup() { kill "$$trunk_pid" 2>/dev/null || true; }; \
	trap cleanup EXIT INT TERM; \
	for _ in $$(seq 1 240); do \
		kill -0 "$$trunk_pid" 2>/dev/null || { echo "trunk exited before http://localhost:$(PORT) was ready" >&2; exit 1; }; \
		curl -sf "http://localhost:$(PORT)/" >/dev/null && break; \
		sleep 0.5; \
	done; \
	curl -sf "http://localhost:$(PORT)/" >/dev/null || { echo "trunk did not answer on port $(PORT)" >&2; exit 1; }; \
	cd "$(CURDIR)"; \
	cargo run -p studio-app
