# Microduck Studio app shell

Tauri 2 + Leptos 0.9 desktop workbench for one duck. The Connect panel talks to
a robot over LAN or a Unix socket; the Simulate panel starts the `duck-body` +
`robotd --sim` twin, gates an ONNX policy, and records `robot.state` to CSV; the
Train panel runs `microduck_rl`'s own `uv run train` locally or over SSH and
tracks its reward curve, checkpoints and history; Models imports, exports and
publishes policies from a local library; Deploy fetches one from the Hub or loads
a slot from a path the duck can see. The title bar keeps a local profile name;
the Simulate panel checks the runtime paths before a start.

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
- Trunk 0.21 (0.22 needs Rust 1.96): `cargo install trunk --version =0.21.14 --locked`
- Tauri CLI 2.11 (2.12 raises its MSRV): `cargo install tauri-cli --version =2.11.0 --locked`
- The host WebView stack Tauri needs (macOS: Xcode command-line tools;
  Linux: `webkit2gtk-4.1` and the Tauri prerequisites for your distro).
- Training and export: a `microduck_rl` checkout with its `.venv` synced, and
  `uv` on `PATH`; remote runs additionally need working key-based SSH.
- Publishing: Hugging Face credentials already present for `uv run publish`
  (`hf auth login` or `HF_TOKEN`). The studio never stores a token.

## Run

```bash
# The desktop window, one command: Trunk and the debug shell together.
make -C apps/studio dev           # from the repository root

# Frontend only, in a browser.
trunk serve                       # http://localhost:1420

# The desktop window, when the Tauri CLI is installed.
cargo tauri dev
```

`make dev` lives in `apps/studio/Makefile`. It starts `trunk serve` from this
folder, waits for `http://localhost:1420`, then runs the debug `studio-app`
binary, which loads that URL through `devUrl`; closing the window or Ctrl-C
stops both. The other two commands run from `apps/studio/studio-app`.

## Package (macOS)

```bash
cargo tauri build --bundles app
```

`beforeBuildCommand` runs `trunk build --release`; the bundle is written to
`target/release/bundle/macos/Microduck Studio.app` (the workspace target
directory). It is an unsigned development bundle: distributing it needs a
Developer ID identity and notarisation, which v1 does not do. `tauri.conf.json`
sets the macOS minimum to 12.0 and uses `icons/icon.icns`.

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
