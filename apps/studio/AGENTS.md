# Working in `apps/studio`

The desktop workbench is a non-released workspace member. `docs/design/studio-app-design.md`
owns what it does and why; this page owns how the code is arranged, so a change lands in the
right layer the first time.

Read this before adding a crate, a module, an error, or a helper.

## Coding standard: ub-mode

Every change follows Uncle Bob's [`ub-mode`](https://github.com/unclebob/ub-mode):
**First make it work, then make it right, then follow practice.**

**Work**

- One decision lives in one place; ship the smallest edit that solves the problem.
- Get the data shape right before writing logic; make illegal states impossible to represent.
- Write the failing test first, see it fail for the expected reason, then make the smallest change
  that passes. If an honest test is impractical (hardware, a window), say so and add the smallest
  observable check instead of a bad test.
- Parse untrusted data once at the boundary; inside, trust the parsed value.
- Make operations idempotent: a retry, or a crash halfway through, ends in the same state.
- Do not share mutable state. If a concurrent writer would matter, give each writer its own; if
  they must share, allow exactly one writer and enforce it in the structure.

**Right**

- Fix the root cause; a guard that hides a crash is not a fix.
- Sequence work into small verifiable units; finish one and check it before the next.
- Test behavior, not implementation: call the code the way its user does and assert what that
  user sees.
- Keep every function under **CRAP 10** (`complexity² × (1 − coverage) + complexity`),
  duplication **below 0.8**, and mutation survivors at zero. The companion tools are
  [`crapper`](https://github.com/unclebob/crapper),
  [`dryer`](https://github.com/unclebob/dryer) and
  [`mutator`](https://github.com/unclebob/mutator). If one is not installed, say so and use the
  closest deterministic check; never claim it ran.
- Refactor by pinning behavior, changing structure, and proving behavior did not change.

**Practice**

- Keep a log of actions and reasons; report it when the change is done.
- Commit often, in small ordered commits. Each commit says why, what changed, and how it was
  proved.
- Push to the main line only when the branch has been reviewed and is green.

The Rust baseline already enforces part of this: `cargo fmt`, clippy with `-D warnings`,
`cargo test`, and the numeric error-code table. The companion tools are additional gates, not
replacements.

## Layers

Dependencies point inward. A lower layer never imports a higher one.

| layer | crates | may depend on | must not |
|---|---|---|---|
| L0 domain | `studio-core` | `serde`, `serde_json`, `thiserror` | tokio, filesystem writes, processes, network, UI |
| L1 adapters | `studio-robot`, `studio-runtime`, `studio-logging` | L0 | UI, Tauri, another adapter's private modules |
| L2 shell | `studio-app` (W3) | L0, L1 | parse protocol lines or own runtime file layouts |
| tool | `studio-probe` | L0, L1 | become a library the app depends on |

Rules that follow from the table:

- **UI calls typed methods, never JSON.** A Leptos component asks `studio-robot` for
  `robot.policies`; it does not build a JSON-RPC envelope. Protocol literals live in
  `studio-robot` only.
- **Adapters do not call each other directly.** If `studio-runtime` needs a robot fact, the
  app passes it in, or L0 owns the shared type.
- **L0 stays pure.** Domain values, error codes and helpers only. If a function needs a
  socket, a child process or a database, it is an adapter.
- **One owner per mechanism.** `docs/README.md` assigns it; the other page links.

## Folders

```
apps/studio/
├── PARITY.md                 WonderRL capability → evidence → exact/approx/out
├── AGENTS.md                 this page; CLAUDE.md is a symlink to it
├── studio-core/              L0
│   └── src/
│       ├── domain/           entities and value objects; no I/O
│       ├── error.rs          the only error type and the only code table
│       ├── model/            ONNX metadata reader + static policy shape gate
│       ├── util/             time, path, JSON helpers shared by every layer
│       └── i18n.rs           locale and catalogs
├── studio-logging/           L1: one tracing setup for every binary
│   └── src/lib.rs            console + daily file, filter, guard
├── studio-robot/             L1: the robot's control contract
│   └── src/
│       ├── transport/        ControlTransport, fake, unix, WebRTC, BLE
│       ├── rpc.rs            id table, notifications, state watch
│       └── call.rs           typed wrappers over Call (W2)
├── studio-runtime/           L1: on-demand Python runtime
│   └── src/
│       ├── manifest.rs       schema, platform, accelerator, component DAG
│       ├── source/           HTTP range + fake failure modes
│       ├── disk.rs           free-space guard before a download
│       ├── store/            SHA256 CAS, partial resume, file lock, GC
│       ├── install/          plan → disk check → resume → verify, single-flight
│       ├── library.rs        model library: SHA256 identity, ONNX gate, export, publish
│       ├── supervisor.rs     process group, TCP/Unix health, logs, restart budget
│       ├── sim.rs            body + robotd --sim orchestration, rollback on failure
│       └── training.rs       list-envs registry, uv/ssh command, progress, checkpoints
├── studio-app/               L2: Tauri 2 + Leptos (W3)
│   ├── src-tauri/            commands, app state, window, updater
│   │   └── src/              session.rs, simulation.rs, viewer.rs, recording.rs, training.rs, models.rs, environment.rs, profile.rs, workspace.rs, commands.rs, lib.rs
│   ├── ui/                   components, theme tokens, zh/en copy
│   │   └── src/              app.rs, connect.rs, simulate.rs, viewer.rs, train.rs, models.rs, deploy.rs, widgets.rs, api.rs, tauri.rs
│   ├── index.html            Trunk entry; builds studio-app-ui
│   └── Trunk.toml            dev server on 1420, output ui/dist
└── studio-probe/             headless CLI for transport and CI checks
```

A folder that does not exist yet is marked with the milestone that creates it. Do not create
it early as an empty placeholder; create it with its first real type and test.

## Error codes

`studio-core/src/error.rs` is the only place an error becomes a code.

| range | owner |
|---|---|
| `1000–1999` | transport: connect, read, write, closed |
| `2000–2999` | protocol and RPC: malformed line, timeout, robot rejection |
| `3000–3999` | runtime: manifest, install, checksum, disk, launch |
| `4000–4999` | models: invalid file, missing slot |
| `5000–5999` | training: launch, job failure |
| `6000–6999` | workspace and UI state |
| `7000–7999` | logging and telemetry |
| `9000–9999` | internal |

Rules:

- Codes are pure digits: `1001`, not `S1001`, not `ERR-1001`. The number is the whole
  identifier; do not add a prefix in the UI or in logs.
- Add a variant to `ErrorCode`, a branch to `as_u32`, and an entry in `ErrorCode::ALL`.
  `codes_are_unique` fails if two variants share a code.
- **Never renumber or reuse a shipped code.** The number is what support and the UI match on;
  the wording can change, the code cannot.
- Public adapter functions return `studio_core::Result<T>`, not a crate-local error.
- The UI shows `error.coded()` (`[2003] rpc error -32601: …`); logs use the same string.
- A robot-provided JSON-RPC code stays in `Error::Rpc { code, message }`; the studio code says
  the category, the robot code says what it rejected.

## Utils

`studio-core::util` is the shared toolbox. Anything two adapters would otherwise each write
belongs here.

- `time`: epoch milliseconds and elapsed formatting.
- `path`: `~` expansion and `safe_join`, which rejects absolute paths and `..`.
- `json`: object access and secret redaction before logging.

Rules: no domain decisions, no network, no child processes, no database. A helper takes an
argument, returns a value, and has a test. If a helper needs a new dependency, add it to the
workspace `Cargo.toml`, not to a random crate.

## Logging

Rust's structured stack is `tracing` (events and spans) plus `tracing-subscriber` (format and
filter); `log` exists but is a facade with less structure for async work. The studio uses
`tracing` everywhere.

- **One initializer.** `studio-logging::init` installs the global subscriber. `studio-app` and
  `studio-probe` call it once in `main` and hold the returned guard; no other crate installs a
  subscriber.
- **One format.** UTC RFC3339 timestamp, level, target and message on stderr. `--log-dir`
  adds a daily `studio.log`; `--log-json` makes that file JSON lines. File logs never use ANSI.
- **One filter.** Explicit `--log-level` wins, then `STUDIO_LOG`, then `RUST_LOG`, then `info`.
- **Libraries emit, they do not print.** Use `tracing::{trace, debug, info, warn, error}`;
  `println!`/`eprintln!` are allowed only for a CLI's actual data output.
- **No secrets.** Log ids, method names and counts, not request params. A JSON payload that must
  be logged goes through `studio_core::util::json::redact` first.
- **Errors carry their code.** Log a failure as `error = %error.coded()`, which yields
  `[2003] ...`, the same string the UI shows.
- **Verbosity.** `info` for lifecycle (session opened, install started), `debug` for per-call
  detail, `trace` for 50 Hz notifications such as `robot.state`.

## Docs

- `docs/design/studio-app-design.md` owns the app's boundary and mechanisms.
- `docs/README.md` indexes it; add a row when a new design page appears.
- `PARITY.md` is the falsifiable contract. A feature that changes behaviour updates its row in
  the same change; an `out` row names the reason, not a hidden difference.
- When code and a design doc disagree, the doc is the bug — fix the doc or the code, do not
  leave both.

## Checks

```bash
cargo fmt --all
cargo clippy -p studio-core -p studio-logging -p studio-robot -p studio-runtime -p studio-probe \
    --all-targets --features studio-robot/webrtc -- -D warnings
cargo test -p studio-core -p studio-logging -p studio-robot -p studio-runtime -p studio-probe
cargo test -p studio-robot --features webrtc
cargo check -p studio-app
cargo test -p studio-app
cargo clippy -p studio-app --all-targets -D warnings
cargo clippy -p studio-app-ui --target wasm32-unknown-unknown -- -D warnings
```

The wasm bundle is built with Trunk from `studio-app/`:

```bash
trunk build --release
```

For day-to-day work, `make -C apps/studio dev` starts Trunk on 1420 and the
debug `studio-app` binary together and needs no Tauri CLI; closing the window
or Ctrl-C stops both.

The macOS `.app` is built by the Tauri CLI (2.11) from `studio-app/`; it runs
`trunk build --release` first and writes
`target/release/bundle/macos/Microduck Studio.app`:

```bash
cargo tauri build --bundles app
```

`studio-app` enables `studio-robot/webrtc`, so the Connect command's LAN path is
part of the app build. The wasm UI is checked separately; a host-target build of
`studio-app-ui` deliberately compiles no UI.

The ub-mode companion gates run on the same tree:

```bash
cargo llvm-cov -p studio-core -p studio-logging -p studio-runtime -p studio-probe \
    -p studio-robot --features studio-robot/webrtc --lcov \
    --output-path apps/studio/target/coverage/lcov.info
crapper --root apps/studio --use-existing-coverage apps/studio
dryer --root apps/studio apps/studio
```

- `crapper` reads `apps/studio/target/coverage/lcov.info`; every non-UI function stays at CRAP
  <= 10.
- The wasm UI and the Tauri `main` are the UI boundary: their CRAP is measured when a browser or
  window test exists. Do not claim a UI test that did not run.
- `mutator` cannot run against a workspace member (Cargo rejects its target overlay). Run the
  mutations in a standalone copy and record the result; never report a full run that did not
  happen.

- Unit tests sit beside the code; protocol fixtures go in `tests/fixtures` and are desensitized.
- Prefer a fake (`FakeTransport`, `FakeSource`, `FakeLauncher`) over a mock; the fake encodes
  the failure modes (late reply, truncated download, crash loop), not just the happy path.
- A UI change gets a light/dark and zh/en golden check once `studio-app` exists.

## Conventions

- Crate names are `studio-*`; module names are singular; error codes are pure digits.
- Logging is `tracing`; libraries never `println!` or `eprintln!`.
- Rust 2024, workspace `rust-version`, Apache-2.0.
- Commit trailers use the repository's `Assisted-by:` line, not `Co-Authored-By:`.
- The app is excluded from `default-members`; never let a release build pull it in.
