# Microduck Studio app shell

Tauri 2 + Leptos 0.9 desktop workbench for one duck. This is the W3 skeleton:
a window, five panels (Connect, Simulate, Train, Models, Deploy), light/dark
tokens and zh/en copy. Every panel is static placeholder content; there are no
robot or runtime calls yet.

The boundary and mechanisms live in
[`docs/design/studio-app-design.md`](../../../docs/design/studio-app-design.md);
the layering rules live in [`apps/studio/AGENTS.md`](../../AGENTS.md).

## Layout

| path | package | role |
|---|---|---|
| `Cargo.toml`, `ui/` | `studio-app-ui` | Leptos CSR frontend, built by Trunk for wasm32 |
| `index.html`, `Trunk.toml` | | Trunk entry and dev-server port (1420) |
| `src-tauri/` | `studio-app` | Tauri shell: window, build script, capabilities |

`studio-app-ui` is a workspace member so `cargo fmt --all` and
`cargo test --workspace` see it; its dependencies are target-gated to wasm32, so
a native build compiles an empty `main`. `studio-app` is the Tauri package and
the one `cargo check -p studio-app` checks.

## Prerequisites

- Rust 1.89 with the `wasm32-unknown-unknown` target:
  `rustup target add wasm32-unknown-unknown`
- Trunk: `cargo install trunk --locked`
- Tauri CLI: `cargo install tauri-cli --version '^2' --locked`
- The host WebView stack Tauri needs (macOS: Xcode command-line tools;
  Linux: `webkit2gtk-4.1` and the Tauri prerequisites for your distro).

## Run

```bash
# Frontend only, in a browser.
trunk serve                       # http://localhost:1420

# The desktop window. Tauri starts `trunk serve` first.
cargo tauri dev
```

Both commands run from `apps/studio/studio-app`.

## Checks

```bash
cargo fmt --all
cargo check -p studio-app
cargo check -p studio-app-ui --target wasm32-unknown-unknown
```

## Versions

- Tauri 2.11.x (2.12 raises the MSRV to 1.90) and tauri-build 2.6.x.
- Leptos 0.9.0-rc2: the newest 0.9 release; 0.9 stable is not published yet.
- Copy uses `studio_core::Locale`; the frontend depends on `studio-core`
  directly because it has no I/O and builds for wasm32.
