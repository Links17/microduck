# WonderRL parity matrix

`exact` = same capability and observable behaviour; `approx` = same flow, different mechanism; `out` = deliberately not in v1.

| WonderRL capability | Evidence | Studio v1 |
|---|---|---|
| Workbench shell, four panels, page transitions, Connect dialog | AOT modules `workbench_*`, `wonder_page_*`; `ui/src/{app,panel}.rs` | exact (train, models, simulate, deploy; connection opens from the rail's status button) |
| Design system, light/dark, custom title bar | AOT modules `wonder_palette/theme/controls`; `ui/style.css`, `tauri.conf.json` | approx (tokens, light/dark, overlay title bar with native traffic lights) |
| Chinese interface, English toggle | AOT UTF-16 string pool | exact |
| Product selection (WonderDuck) | `wonder_product*`, asset `products/microduck.png`; `ui/src/product.rs` | exact (one Microduck card; enter and back) |
| Login, register, forgot password, avatar | `auth_*`, `account_*`, `avatar_picker`; `src-tauri/src/profile.rs` | approx (local profile name only; Hiwonder accounts out) |
| Runtime catalog, download, resume, SHA256 | `runtime_catalog/download/managed_runtime/package`; `studio-runtime/src/{source,store,install}` | out v1 (installer libraries are tested; the app takes a user-provided `microduck_rl` checkout and checks it) |
| On-demand runtime components | Runtime manifest (`macos-arm64-cpu`, `*-cuda`, …) | partial (model export installs the pinned macOS ARM64 CPU bundle on demand; the generic platform/component catalog has no download UI) |
| Local ONNX simulation, six model slots | `simulation_*`, embedded viewer script; `src-tauri/src/{viewer,simulation}.rs`, `ui/src/{simulate,viewer}.rs` | approx (six illustrated slot cards with official/local menus, shared advanced parameters and start/restore footer; offscreen Python MuJoCo frames over loopback; the six official models are discovered in a local WonderRL install and read in place — nothing is downloaded or bundled — so a start needs at least one walking, standing or sit-stand policy from those files or the local library, while pick and both kicks stay optional) |
| Studio simulation action assignments | Model detail → Configure simulation action, viewer controls, MuJoCo bridge | Studio extension: per-workbench slot replacements and named feedforward 61→14 ONNX actions with timed or manual return to the base policy |
| Checkpoint simulation | `simulation_backend`, `checkpoint_browser`; `src-tauri/src/viewer.rs`, `ui/src/viewer.rs` | approx (single checkpoint panel over the model library; the start exports the `.pt` to ONNX with its recorded task, then runs the same viewer) |
| ONNX contract gate (65→15, 61→14) | `studio-core/src/model`, mirrored from `duck-control/src/policy.rs` | exact |
| Skill table editing (`robot.setSkill`/`removeSkill`) | `studio-app/src-tauri/src/session.rs`, `ui/src/connect.rs` | exact |
| Desktop app packaging (macOS `.app`) | `src-tauri/tauri.conf.json`, `studio-app/README.md` | approx (ad-hoc, unsigned) |
| CSV / NPZ / XML inputs | AOT strings, `wonderduck_visuals.py`; `src-tauri/src/{recording,viewer}.rs`, `studio-runtime/src/library.rs` | approx (CSV recording, `.xml` scene, `.npz` to export; no motion NPZ in simulation) |
| Speed multiplier, pause, stop, pose, push | AOT strings, embedded viewer; `resources/studio_viewer.py` | approx (speed, pause, stop, reset, drive, push and pose over the loopback channel) |
| Running screen and end summary | AOT strings, embedded viewer; `ui/src/viewer.rs` | exact (light viewport with FPS, grouped key bar for move/actions/disturbance/simulation, follow-latest log, end button, frozen-log summary with back-to-setup) |
| Local NVIDIA training | `local_training`, `runtime_hardware`; `studio-runtime/src/training.rs`, `ui/src/train.rs` | approx (installed train executable or uv; macOS CPU verified with an imported PT, one training iteration and checkpoint import; Linux GPU execution requires a CUDA host) |
| Training overview and new-task connection dialog | macOS native screenshots, Chinese dark theme; training page browser interaction test | approx (search and status filters, detail selection, cloud connection form, validation, retry and cancel; CPU training is an additional entry; remote provisioning and transient remote status parity unverified) |
| SSH remote training | `ssh_cloud_*`, `wonderduck_remote_job.py`; `studio-runtime/src/training.rs` | approx (OpenSSH password connection, macOS Keychain and a reusable control socket on a custom port; loopback authentication and reuse tested; a real cloud training installation remains unverified) |
| Training task registry | `microduck_rl list-envs`; `parse_task_table` | implemented (reads the registry dynamically; tested with the installed runtime returning its 52-row count as the exit status) |
| TensorBoard / W&B | AOT strings; `--agent.logger tensorboard` | approx (TensorBoard run directory; in-app curve parses rsl_rl output; W&B out) |
| History, reward curves, checkpoints | `training_*`, `checkpoint_browser`; `src-tauri/src/training.rs` | exact (JSON history, parsed curve, `model_<n>.pt` scan; local and SSH live/history checkpoints import into the library with the run task) |
| Model library, import `.pt`/ONNX | `workbench_models`, `model_slots`; `studio-runtime/src/library.rs`, `ui/src/models.rs` | implemented (search/list/detail and import dialog, native file picker, optional name and six slot overrides, canonical-path registration, duplicate refusal, equal-content files at separate paths, source-preserving removal; managed imports keep SHA256 identity) |
| Populated model list, PT/ONNX details, rename and removal | macOS windows with the same two files, zh/dark, 1440 × 900 points at 2×; model-record.cjs; native PT import and source-preserving removal | approx (full-window pixels differing by >16 on any RGB channel: PT 3.18%, ONNX 3.42%, rename 2.62%, removal 2.87%; Studio shell labels and rendering still differ; publish opens from the ONNX row context action; the ONNX detail action starts the viewer with the selected model after project defaults load) |
| Populated library, import validation and advanced export | Matched Chinese dark native macOS windows, same PT/ONNX records; model-record.cjs | approx (full-window pixels differing by >16 on any RGB channel: import 1.32%, empty path toast 1.47%, export 1.84%, advanced 2.62%; additional runtime settings are available; the missing-runtime preparation flow is covered separately below) |
| Missing export runtime on Apple Silicon | Matched 1440 × 900 native windows, ARM64 CPU package 20261115.1, isolated install, original and Studio pause/resume, model-record.cjs | implemented (nested preparation, size, folder selection, determinate download, pause/resume, checksum, offline venv, task discovery and return to export, real PT to ONNX (1×61 → 1×14) in the newly installed environment; whole-window RGB difference above 16: prepare 0.85%, downloading 0.98%, paused 0.83%; paths and progress counters differ) |
| Model library empty state, import and export dialogs | Rebuilt macOS desktop windows, Chinese dark theme, 1440 × 900 points at 2× | approx (pixel differences above 16 on any RGB channel: empty 2.07%, import 2.05%, export 2.46%; export task availability differed between profiles) |
| ONNX export | `microduck_rl scripts/export.py`; `Library::export` | implemented (local or SSH, task choice, local checkpoint candidates, optional motion and save location; same walking checkpoint compared with the installed WonderRL export script on CPU: all 14 actions matched for 128 deterministic 61D observations (seed 20261208); registration failure permits retry to the same save path; desktop interruption recovery remains unverified) |
| W&B run export | Observed advanced export dialog; runtime export CLI | implemented (entity/project/run, optional motion and local ONNX output; live W&B validation pending) |
| Official model download | Official catalog and HTTP sidecars | out |
| Deploy to robot | `robot_deployment`, `microduck_backend`; `ui/src/deploy.rs` | approx (HF `publish` + `policy.fetch`; path load for a shared filesystem) |
| SHA256, provenance confirmation, uncertain result | `robot_deployment` strings; `LoadOutcome::uncertain` | exact (re-reads `robot.policies`) |
| Auto-update | `updates/*` | out v1 (release machinery stays `daemon-v*`) |
| In-app robot video | `media.video` | out v1 (open robot console) |
| Accounts and cloud market | `auth_*`, Hiwonder endpoints | out v1 |
| Windows | AOT windows runtime package | out v1 |
| Batch / multi-robot simulation | AOT strings | out v1 |

`approx` rows are the ones to revisit before calling the clone finished: simulation and deployment use Microduck's native mechanisms rather than WonderRL's embedded runtime and Studio upload API.
