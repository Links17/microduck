# The desktop studio

**Status: under construction.** The shell, the Connect path, the runtime
installer/supervisor, the simulation twin, training orchestration, the model
library, deployment, the local profile and the runtime readiness check are
live; app auto-update stays out of v1 (see below). This page owns the *desktop app's* boundary: what it talks to,
what it downloads, and what it deliberately does not do. It is a workspace tool
like `duckctl` — never cross-built into a release, excluded from
`default-members`, and still covered by `cargo test --workspace`.

## What it is

A Tauri 2 + Leptos desktop workbench for one duck: connect, simulate, train,
keep a model library, and deploy a policy. Its target is feature parity with
Hiwonder's WonderRL, audited in `apps/studio/PARITY.md`. Branding, assets and
copy are Microduck's; the parity matrix is the contract, not a claim of
byte-identical UI.

## Workbench appearance

The desktop shell, simulation action loader and behavior laboratory share the palette and controls in [pollen.css](../../apps/studio/studio-app/ui/pollen.css). Pollen’s simulator uses Anton for display text, system type for prose, and monospace for readouts. Studio bundles Anton for offline use and falls back to system Chinese fonts. Orange primary controls have an ink keyline and a hard offset shadow that retracts when pressed. Yellow identifies the active workbench page. Focus outlines, disabled controls and reduced motion work in both themes. Saved plans, training fields and behavior evaluation share an in-window choice menu. It shows the selected value, supports keyboard navigation and opens above a field when space below is limited. [Pollen simulator controls](https://huggingface.co/spaces/pollen-robotics/microduck-simulator/blob/a0d6bdcb515a73dbcae72ef6b5d281f18cf5da7d/app/src/ui/comic.jsx)

## Layers and folders

The app is four crates with a one-way dependency direction: `studio-app` (Tauri + Leptos) →
`studio-robot` / `studio-runtime` → `studio-core`. The core holds domain values, the error
code table, shared utilities and i18n, and performs no I/O. Adapters own the robot contract
and the on-demand runtime. [`apps/studio/AGENTS.md`](../../apps/studio/AGENTS.md) owns the
exact folder map, the per-folder responsibility and the rules that keep the direction from
inverting; this page does not repeat them.

## Error codes

Every failure that reaches the UI has one stable numeric code from
`studio-core/src/error.rs`. Ranges are `1000–1999` transport, `2000–2999` protocol/RPC,
`3000–3999` runtime, `4000–4999` models, `5000–5999` training, `6000–6999` workspace,
`7000–7999` logging/telemetry, `9000–9999` internal. Codes are pure digits with no prefix,
are never renumbered, and the UI shows `[1001] message`; logs start with the same string.
Robot-provided JSON-RPC codes are preserved inside `Error::Rpc`, not folded into the studio
code.

## Logging

One `tracing` subscriber, installed by `studio-logging`, is shared by the app and
`studio-probe`. It writes UTC RFC3339 lines to stderr and, when a directory is configured,
a daily `studio.log` (human-readable, or JSON lines). The filter is `--log-level`, then
`STUDIO_LOG`, then `RUST_LOG`, then `info`. Libraries emit events and never print; failures
are logged through `Error::coded()` and any payload that must be logged passes through
`util::json::redact` first. [`apps/studio/AGENTS.md`](../../apps/studio/AGENTS.md) owns the
developer-facing rules.

## Transport

The robot's control contract is owned by [`remote-webrtc.md`](remote-webrtc.md)
and [`duck-ipc-proto`](../../duck-ipc-proto/src/lib.rs). The studio consumes it
and adds nothing:

- **LAN**: `ws://<robot>:8443` signalling (`welcome` → `list` →
  `startSession` → `peer{sdp,ice}`), then JSON-RPC 2.0 NDJSON on the `control`
  datachannel.
- **BLE**: the same lines over `btd`'s framing, for pairing and discovery.
- **Unix socket**: `/run/robotd.sock` on the board, for development and the
  `duck-body` twin.

`mediad` deliberately does not correlate replies
([`remote-webrtc.md`](remote-webrtc.md) §5). The studio's RPC client owns the
`id` table, drops late or unknown-id replies, keeps the latest `robot.state`,
and never retries a mutating call.

Rust WebRTC ↔ GStreamer `webrtcsink` interoperability is the first thing to
prove. If the `webrtc` crate cannot complete DTLS, the client moves to
`gstreamer-rs`, which is the robot's own stack.

## The command boundary

The UI never opens a transport or builds a JSON envelope. One `StudioState` in
`studio-app/src-tauri/src/session.rs` owns the current `RobotClient` and its
generation; the Tauri commands in `commands.rs` are thin wrappers over its typed
methods. `connect` accepts a tagged `{kind: "lan"|"unix"}` request, replaces any
current session, and starts two forwarding tasks:

- `robot.state` is emitted as `robot-state`; the UI keeps the latest sample.
- every other notification is emitted as `robot-notification`.

The forwarder stops when the session generation changes, so a reconnect cannot
leave an old stream writing into the new panel. Commands fail as
`{code, message}`, with `code` from the shared numeric table.

Three command families sit beside the robot calls. `sim_start` / `sim_stop` /
`sim_status` own the twin described below; `inspect_model` runs the static ONNX
gate and returns the accepted contract; `start_recording` /
`stop_recording` own the CSV writer. The `training_*` family in
`src-tauri/src/training.rs` owns the one active run and its persisted history,
and `models_*` / `model_*` own the local library. `robot_load_policy` closes the
deploy loop by reporting the slot the robot says it now runs. Blocking process
and file work runs on `spawn_blocking`, so a slow MuJoCo start cannot stall the
WebView's event loop.

Robot control is typed all the way down. `robot_set_skill` and
`robot_remove_skill` mirror `robot.setSkill` / `robot.removeSkill` with the
protocol's own `SkillParams` shape: a name is required, and path, duration and
the three-axis command are optional, where omitted means the robot's default.
The boundary refuses an empty name, a non-positive duration and a non-finite
command before a session is needed. The Connect dialog's trajectory view is
derived from `robot.state`: it keeps the last 3,000 distinct odometry positions,
normalises them into a 100×100 viewBox with the y axis flipped, and clears on
disconnect. It is a view, not a recording.

The wasm side is split the same way. `ui/src/tauri.rs` is the only module that
touches `window.__TAURI__` (`app.withGlobalTauri`); `ui/src/api.rs` mirrors the
command payloads in camelCase and wraps each command. A plain browser has no
`__TAURI__` object, so every call fails as a normal UI error instead of a panic.

`Trunk.toml` and `index.html` in `studio-app/` build the `studio-app-ui` binary
into `ui/dist`; Tauri's `devUrl` is `http://localhost:1420` and
`frontendDist` is `../ui/dist`.

## Runtime components

The installed app carries no Python. A component manifest
(`schema`, `revision`, `platform`, `accelerator`, `components[]`) names
independently downloadable pieces:

| component | contents | loaded when |
|---|---|---|
| `python-base` | CPython 3.12 + uv | first simulation or training |
| `sim-cpu` | mujoco, onnxruntime, numpy | simulation / export |
| `train-cuda` | torch, warp-lang, mjlab, rsl_rl, BAM | training on an NVIDIA host |
| `assets` | scenes, appearance meshes, official models | simulation |

Versions follow `microduck_rl`'s `uv.lock`, never a floating resolve on the
user's machine. The install path is one mechanism in `studio-runtime`:

- `HttpSource` turns each read into a `Range` request, accepts a 206 at the
  asked offset and discards the prefix of a 200, follows redirects with a hop
  limit, retries 429/5xx with a bounded backoff, and reports the total from
  `Content-Length` or a `Content-Range` probe.
- The installer refuses a download that does not fit on disk before writing,
  excluding components already in the store.
- The store writes a deterministic `.partial-<sha256>`, hashes it again on a
  later attempt and resumes from `Upload::written()`, verifies size and SHA256,
  then publishes with a hard link. A `.lock` file plus an in-process mutex make
  one writer across processes; `Store::gc` removes objects outside a caller's
  keep set and leaves partials alone.
- `Supervisor` starts a sidecar in its own process group, reserves a port,
  probes readiness with TCP **or a Unix socket**, keeps a bounded stdout/stderr
  ring, restarts a crash only within a budget, and stops the group with SIGTERM
  then SIGKILL. The socket variant exists because `robotd --sim` publishes only
  a Unix socket, not a health port.

A failed transfer never exposes a visible component. A partial is a hidden
resume point, not an installed artifact.


## Simulation

The studio orchestrates Python MuJoCo; it does not reimplement physics or
rendering. Two entry points share the twin
([`simulation.md`](simulation.md) owns the seam).

The Simulate panel bundles a pinned build of the Pollen Robotics Microduck Simulator. The scene can load a local ONNX file or read an ONNX library entry by ID through the desktop shell. The official loader validates inference before replacing the walk, sit/stand or episodic slot. Explicit-state LSTM graphs consume the preceding tick’s hidden and cell tensors, reset at episode boundaries. R ends a running local trick early. At exit the official walker takes over if upright, otherwise the existing stand recovery runs from the current pose. Checkpoint handoffs open the native viewer. **ONNX inference**
shows the six robot policy slots — walking, standing, sit/stand, ground pick,
left kick and right kick — as illustrated cards. A per-slot menu offers the
official default, the local records whose task matches that slot, and a restore
row. Local simulation runs the Pollen microduck_rl checkout selected by
MICRODUCK_RL_ROOT, the repository field or the default ~/Documents/github/microduck_rl.
The Studio data directory's policies/current contains the official Pollen policy set
installed by scripts/seed-policies.sh. Imported models override individual slots.
An explicit XML scene takes priority. With either kick slot bound, the inference
script chooses its ball scene. Other runs use the lightweight apartment scene
when the checkout provides it, or the inference script’s default otherwise.
**Checkpoint
simulation** is a single panel over the model library: one `.pt` record is
resolved, its recorded task selects the policy slot, and the backend exports it
before the run. Both modes share the collapsible advanced block: repository
root, colourway, custom `.xml` scene, initial X/Y/yaw velocity, CSV capture,
copy-command and the local process record. `viewer_preview` returns the exact
command a start would use without launching it; the copy action puts that
command on the clipboard.

The **policy viewport** runs `infer_policy.py` under
`src-tauri/resources/studio_viewer.py`. The bridge replaces
`mujoco.viewer.launch_passive` with an offscreen `mujoco.Renderer` and replaces
the terminal input with a JSON-line reader on the child's stdin. Frames travel
to the app as JPEG over a loopback TCP socket the Rust side opens
before the child starts; the bridge encodes them with Pillow, so the app never
converts or encodes pixels and the socket carries the compressed size instead
of width×height×4 bytes. The request for each frame is six doubles (orbit,
pan, zoom, reset). The Rust side asks for the next frame as soon as the current
one arrives, so the bridge renders while the app forwards the JPEG frame
it just read. Only the first light casts shadows — each casting light renders
the whole scene into a 4096² shadow map every frame, and a fill light's second
shadow costs about as much as the rest of the frame. Driving, speed, pause,
push, pose, reset and colourway are
commands on the same channel, including the `g`/`y`/`k`/`l` behavior keys. The
running screen paints those frames on a canvas under an FPS pill and puts the
same commands on a grouped key bar (move, actions, disturbance, simulation) with
`W`/`S`/`A`/`D`/`X`/`G`/`R`/`Q`/`E`/`Space`/`T`/`P` shortcuts; its log card
follows the newest line until the user unticks it. Ending freezes the log with
"Quit requested"/"Inference stopped." and shows the end summary; the summary
never reads the stopped viewer. A window that closes mid-stream is a normal end,
not a crash. Each `.pt` checkpoint is exported first with
`scripts/export.py <task> --checkpoint-file … --onnx-file …`; the export is
reused while it is newer than the checkpoint. `save_csv: "auto"` writes
under `<root>/.studio/exports/sim-<millis>.csv`. A Rust scene renderer is
post-v1 and must be validated against `infer_policy.py --save-csv`.

The **deploy-verification twin** is `duck-body` + `robotd --sim`. Its
`sim_start`/`sim_stop`/`sim_status` commands and the runtime supervisor remain,
but the simulation page no longer embeds their controls; it is exercised from
`studio-probe` and tests rather than the policy console.

`studio-runtime::Simulation` starts the twin's two halves in the order that matters:
the MuJoCo body first, then the daemon, both supervised. It reserves the body
port, substitutes it into `robotd --sim 127.0.0.1:<port>`, and waits for the
daemon's Unix socket. A failure on either half stops both, and the body's port
is chosen per run so two twins do not collide. The shell then connects that
socket through the ordinary `StudioState` path — simulation is a transport, not
a second RPC stack. `sim_stop` closes the session only if it is the twin's
socket; a real robot connected in the meantime is left alone.

The **model gate** is static and pure. `studio-core::model` reads only the ONNX
graph's declared inputs and outputs (a small protobuf reader, no ONNX Runtime
dependency) and accepts two contracts: `mouth-v1` (65 observations → 15
actions) and `legacy` (61 → 14, what `robotd` deploys today). It enforces float32
tensors, a batch of one, a feed-forward `obs -> action` graph or the explicit
state `obs/h_in/c_in -> actions/h_out/c_out` LSTM graph, matching positive
state shapes, and the 1,048,576-element state limit. The rules mirror
`duck-control`'s load-time check; `robotd` remains the final gate because a
declared graph can still fail to run.

The **CSV recorder** follows the session's `robot.state` watch, so it records
the same snapshots the UI shows and stops when the session is replaced. Its
schema is fixed at 50 columns — time, policy, loop, movement, safety, gravity,
odometry, fifteen joints and fifteen targets — and missing facts are blank, not
shifted. `stop_recording` flushes and reports the row count. A motion `.npz`
travels through ONNX export as `--motion-file` for tracking tasks; it is not a
simulation command. Custom scenes are `.xml` and are passed as `--scene`.

## Training

The [teaching workflow](studio-teach-a-behavior.md) owns goal interpretation, behavioral evaluation, recorded demonstrations, checkpoint lineage and composite skill training.

SenseCraft GPU jobs are owned by the server across desktop disconnects. The Training panel combines local, SSH and SenseCraft jobs in one chronological history with a shared status filter. The managed detail shows real runner metrics, the reward curve and verified checkpoint and policy downloads through the model library. Its ONNX handoff opens the existing simulator. [Service configuration and lifecycle](../../services/sensecraft-gpu/README.md).

The studio runs the project's training command and reads its task registry with
`list-envs`. It uses the installed virtual environment's entry points when
available and otherwise invokes them through `uv run`. The registry parser
accepts mjlab's row-count exit status and keeps the rows for this robot.
Local training on macOS uses the CPU. SSH training uses the remote host's
device configuration.

The training page lists runs and filters them by task, run name and status.
The selected run owns the progress, logs and checkpoint actions in the detail pane.
New training opens the SSH connection dialog. The local entry and a checkpoint
handoff from Models open the configuration form for the local runtime.
On macOS, opting to remember a cloud password stores it in Keychain. SSH
commands reuse an authenticated control socket for the selected endpoint.
A clean process exit marks a run completed. An explicit stop marks it stopped.

A request becomes one never-restarting supervised process
(`Supervisor::process`, `max_restarts: 0` — a crashed training run is a result,
not a sidecar to revive):

```text
uv run train <task> --env.scene.num-envs N --agent.max-iterations N \
  --agent.save-interval N --agent.seed S --agent.experiment-name studio \
  --agent.run-name studio-<job> --agent.logger tensorboard
```

A resume adds `--agent.resume True --agent.load-run <dir> --agent.load-checkpoint
<file>`. Over SSH the same line runs through the system `ssh` in the remote
repository, with `BatchMode=yes` (the app cannot answer a password prompt, so a
host that needs one must fail) and `ConnectTimeout=15`; every remote token is
single-quoted. Local runs set the child's working directory to the repository
root, because mjlab writes `logs/rsl_rl/studio/<timestamp>_<run-name>/` there.

rsl_rl prints a progress block per iteration, so the log the supervisor captures
is also the progress source: `Learning iteration i/n`, `Mean reward`,
`Mean episode length` and `ETA` are parsed from the last block, and every block's
reward becomes a curve point. No TensorBoard reader exists in v1; TensorBoard
watches the same run directory, and W&B stays out.

A finished run keeps its progress visible until another run replaces it. One run
at a time. History is one JSON record per job under the platform data directory
(`~/Library/Application Support/Microduck Studio/training` on macOS), written at
start and again at stop; a record still marked running when this process does not
own it is shown as interrupted. Checkpoints are the `model_<iteration>.pt` files
in the newest run directory; over SSH that scan is an explicit request, not part
of the one-second poll. For local and SSH jobs, the live and history views can import
a listed checkpoint into the model library. The shell resolves its iteration
against the saved job and passes the task and source path to the library. SSH transfers stream into a temporary directory that is removed after import.

## Models and deployment

On macOS the workbench can display the product thumbnail from an installed WonderRL app, falling back to the built-in Microduck illustration. The model page opens import and export dialogs from its header. The context action on an ONNX record opens Hub publishing. Advanced export options provide a project picker, checkpoint candidates, W&B input and a motion file. Runtime settings beside the project picker expose SSH and local command overrides. Import accepts a display name and an optional explicit simulation slot. Existing records without a slot retain task-based matching. The export dialog can discover the installed runtime’s tasks and browse checkpoints under a selected project’s logs/rsl_rl directory.

When local export has no registered tasks, it offers the macOS ARM64 CPU runtime. The dialog shows the package size and installation folder before download. Studio resumes a partial transfer in that folder, checks the pinned size and SHA-256 before extraction, and syncs the locked environment offline using the bundled Python and uv. It publishes the project location after probing the environment. The export form then shows the installed tasks and retains the checkpoint and output fields. The same installed project is available to simulation and on the next launch.

The library keeps one JSON record per model. Manual imports register the canonical
local file path. A repeated path leaves its record intact. Equal bytes at two
paths can have different names and slots. Removing a linked record preserves
the user's file. Existing managed records, training transfers and exports keep
their content-addressed files. The SHA256 records the bytes observed at import.
ONNX imports pass the policy gate. Checkpoints acquire a policy contract on export.

A local export with an empty checkpoint field resolves the selected library record.
An explicit path selects the input on the chosen target. With an installed project
interpreter and the default launcher, Studio runs the local export script in that
environment. Otherwise it uses the configured uv executable.

The export dialog also accepts a W&B entity/project/run through the repository script’s `--wandb-run-path` argument. An optional absolute save path receives a copy of the verified ONNX.

Export runs the repository's own script:

```text
uv run scripts/export.py <task> --checkpoint-file <abs> --onnx-file <out>
```

Locally, `out` is a temporary file; over SSH the same command runs in the remote
repository and writes under `<root>/.studio-export`, then the studio reads it
back with `ssh cat` and imports it. Publishing runs
`uv run publish --onnx <file> --repo <org/name> --kind episodic|perpetual
[--duration-s N]` on this machine, using whatever Hugging Face credentials the
environment already has (`hf auth login` or `HF_TOKEN`); the studio never asks
for or stores a token. The URL the command prints is recorded on the model.

An official Microduck is discovered by its Bluetooth service advertisement. Selecting a nearby robot opens the LAN session at its advertised IPv4 address on port 8443. Robots without a usable address remain visible and manual address entry stays available.

For a WonderDuck running its model console, the deployment panel inspects the host on port 8090 and uploads the selected ONNX files into loaded slots. Each upload is checked against the device-side SHA256 and filename before advancing to the next slot. Official selections download the slot-specific ONNX from the WonderRL distribution server and validate it before upload. A failed readback stops the batch.

For a Microduck robotd session opened from the sidebar, deployment has two paths. `policy.fetch` matches a
published repo into the robot's own library — the path for a networked duck.
Loading by an absolute path is for a duck that can see this filesystem (the
simulation twin or a developer board); the panel shows the chosen file's SHA256
and requires an explicit confirmation. After an accepted `robot.loadPolicy` the
studio re-reads `robot.policies` and reports `uncertain` when the slot does not
name the requested file, instead of claiming a deployment that fell back. There
is no signing scheme: provenance, revision, commit and hash are shown, and the
person confirms.

## Local profile and environment check

The window uses a macOS overlay title bar (`titleBarStyle: Overlay`,
`hiddenTitle`): the rail's head is a drag region and leaves room for the native
traffic lights. Before the workbench, the product-selection screen presents one
Microduck card; entering the workbench, and the rail head's back chip, move
between the two without recreating the shell. Inside the workbench the rail
holds the brand, the current product, the four panel entries and a status button
that opens the Connect dialog.

The rail's foot carries a name kept in `<data>/profile.json` and nothing else:
no account, no token, no network. Saving an empty name returns the shell to a
guest. WonderRL's Hiwonder sign-in has no counterpart because the studio does
not join that service.

The environment-check commands (`environment_check`) still report the
repository, `.venv`, `duck-body`, `robotd`, params and `libonnxruntime` as
absolute paths with ready/missing, so "the body did not start" has an answer
before the process exists; the policy console does not show that table. The
Python runtime itself is still user-provided; the installer component work
remains post-v1.

## Packaging

`tauri.conf.json` bundles a macOS `.app` for 12.0 and later, with
`icons/icon.icns` and the DeveloperTool category. `cargo tauri build --bundles
app` (Tauri CLI 2.11, whose MSRV matches the workspace's Rust 1.89) runs
`trunk build --release` first and writes
`target/release/bundle/macos/Microduck Studio.app` in the workspace target
directory. The bundle is ad-hoc signed by the linker and not notarised:
distribution needs a Developer ID identity and a signing/notarisation step,
which v1 does not add. The app stays out of `default-members`, so a normal
release build never pulls the desktop shell in.

## Not in v1

Rust MuJoCo physics, Windows, macOS local training, W&B integration, remote
rendezvous beyond HF OAuth on publish, app auto-update, official-model download
or bundling (a local WonderRL install is read in place), W&B export, in-app
video, and multi-robot simulation. Each is `out`
in `PARITY.md`; adding one starts with this page, not with a flag.

### Nearby robot Wi-Fi setup

The deployment connection dialog discovers robots by their BLE service. For a selected robot, Studio delegates status, network scan, join and label setup-code registration to the official desktop duckctl installed in ~/.local/bin or on PATH. No advertised IPv4 address is required. A returned IPv4 enables the existing LAN connection action.
