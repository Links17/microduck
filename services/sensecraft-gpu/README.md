# SenseCraft GPU pilot

A Studio service for single-GPU AutoDL Pro jobs. The API owns job history and artifacts; a single worker reconciles instance allocation and cleanup. Both processes and the persistent volume live on the server. Studio may disconnect after submission. The first deployment uses a mounted filesystem and SQLite; back up the whole volume, including model objects.

## Prepare a release

From a trusted Microduck RL checkout, run `git archive --format=tar.gz HEAD > /path/to/sensecraft-gpu/bundle.tar.gz`. Include the project at archive root with its uv.lock, assets, scripts/export.py and registered tasks. Set `TRAINING_BUNDLE_HOST` when the archive lives outside the Compose directory. The service pins the digest on submit. Keep the mounted bundle immutable until outstanding jobs finish. A prepared CUDA training image with Python, curl, bash, sshd and uv reduces paid startup time. The public-image bootstrap also looks for AutoDL's Miniconda and installs uv if necessary.

Create a private .env on the server (mode 0600). Replace the placeholders with independent credentials and the selected specs. Each Studio token identifies one owner.

```dotenv
AUTODL_API_TOKEN=<provider developer token>
AUTODL_IMAGE_UUID=<tested Pro image UUID>
STUDIO_TOKENS={"alice":"<random token of at least 32 characters>"}
AGENT_SECRET=<separate high entropy signing secret>
GPU_SPECS=v-32g-p
TRAINING_TASKS=Mjlab-Velocity-Flat-MicroDuck,Mjlab-SitStand-Flat-MicroDuck,Mjlab-BallKick-Flat-MicroDuck,Mjlab-Roulade-Flat-MicroDuck
TRAINING_BUNDLE=/bundle.tar.gz
DATA_DIR=/data
PORT=7823
CUDA_MIN=128
MAX_JOB_SECONDS=3600
WHEEL_MIRROR=https://mirrors.aliyun.com/pypi/packages/
```

The optional HTTPS wheel mirror transports the locked wheel files with their original hashes. Leave it empty to use the package hosts in the lockfile.

Run `docker compose up --build -d`. Terminate HTTPS at a reverse proxy in front of 127.0.0.1:7823. The worker and API share loopback so an SSH reverse tunnel can provide a job-scoped callback from inside each instance. Limit proxy upload size according to the artifact limit. Scope provider credentials to this service. The GPU receives only its own callback capability. A mounted filesystem is sufficient for this single-server release; horizontal worker scaling requires a distributed lease and shared object store.

On macOS configure `~/Library/Application Support/Microduck Studio/sensecraft-gpu.json` with mode 0600 and the following keys:

```json
{"url":"https://your-service.example","token":"<Studio token for the user>"}
```

Open Training → New training → SenseCraft GPU and explicitly select a behavior and terrain, then a card, iteration count and environment count. The service catalog lists the task IDs allowed for this exact training bundle. Populate TRAINING_TASKS from the bundle’s registered environments for each release. Each submission starts a new policy training run, including when an instance is reused. Managed, SSH and local runs share the task list, search and status filter. The managed detail view shows the last reported iteration, mean reward, mean episode length, ETA and up to 200 reward samples. Jobs refresh every four seconds. Cancel an active job here to initiate resource cleanup. Download the checkpoint to the model library or download the verified ONNX and open its simulation. The same environment chooser opens the local and SSH workflows.

## Operations

- GPU choices come from the server allowlist of documented AutoDL Pro spec IDs. The Pro API documents the spec table and instance lifecycle. It does not expose a live inventory endpoint. The worker confirms capacity on creation and retries an explicit stock rejection up to three times. See the [AutoDL Pro API](https://www.autodl.com/docs/instance_pro_api/).
- The API returns an idempotent job ID before allocation. A create timeout is reconciled by exact per-job instance name. If no match appears, inspect the provider account before retrying; a second paid instance must never be created speculatively.
- The worker processes one allocation at a time. `MAX_JOB_SECONDS` is a wall-clock cap, not a monetary limit. The worker powers off instances after terminal jobs. A confirmed stopped instance retains its system disk and is reused only by the same owner, GPU spec and image UUID. On a matching submission the worker starts that instance by its UUID. An expired or manually released instance is recreated after checking provider inventory. Retained disks incur AutoDL storage fees. Operators can release idle instances in the provider console. Monitor any terminal job whose resource is still allocated/stopping and any long-lived confirming allocation. Provider-side spend alerts remain necessary if the entire control server goes offline.
- A failed ONNX export leaves its checkpoint downloadable. The service stores the latest uploaded intermediate and final checkpoint by name and serves immutable bytes by digest. No physical deployment runs.
- API routes: GET /v1/catalog, POST and GET /v1/jobs, GET /v1/jobs/{id}, POST /v1/jobs/{id}/cancel, GET /v1/jobs/{id}/{checkpoint.pt|policy.onnx}. All require a user Bearer token.
- GET /v1/plans lists the authenticated owner’s saved versions. POST /v1/plans/resolve interprets a goal and POST /v1/plans saves it. An optional plan_id on job submission must match the owner, task and bundle. See the [teaching design](../../docs/design/studio-teach-a-behavior.md).
- Run `python -m unittest discover` in an environment with requirements.txt installed.

## Reuse the validated GPU image

Set `AUTODL_IMAGE_UUID` in the worker deployment to the private Pro image that passed acceptance. The API records that exact UUID when the job is submitted. Queued jobs and allocation retries keep their selected image across a deployment update. The image carries the Linux CUDA runtime, Python interpreter, uv package cache, EGL library and compiled Warp kernels. The runner still downloads the pinned project bundle for each job and synchronizes its lockfile. A new task or source revision can reuse the image and fetch only changed dependencies.

Version image updates separately from training jobs. Validate the checkpoint and ONNX through Studio, including inference in the official scene. Before snapshotting a candidate, persist its artifacts, remove the per-job workspace and credentials, and keep the dependency caches on the system disk. Power off the candidate and use AutoDL's image save operation. Wait for the private image to reach `finished`, then run a short training and export from a fresh instance of that UUID. After verification, record the image UUID and training bundle SHA256 in the deployment configuration. Keep the previous UUID available for rollback.


## Behavior training and checkpoint inputs

Studio saves validated 50 Hz demonstrations with `POST /v1/demonstrations`. A job for `Studio-ImitateWalk-Alpha-v1` or `Studio-RollStandWalk-Alpha-v1` submits the returned digest and one learner. The optional verified reference networks select the transfer trainer. The dataset and the PT are scoped to the job owner. A worker receives read access to the inputs selected for its attempt through its existing job capability.

A submission can include `parent_job`. The service pins the parent checkpoint digest and requires the same task, training bundle, image and trainer. A terminal job with a verified PT can be resumed even if ONNX export failed; an ONNX alone supplies playback. Training on a reused instance still creates a separate artifact directory for the new job. Capacity conflicts when waking a saved instance wait under the existing job deadline and can be cancelled.

The [teaching design](../../docs/design/studio-teach-a-behavior.md) owns the user workflow, scorer thresholds and observed model quality.
