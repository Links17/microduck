"""Executed inside one leased GPU. Only receives a capability for its own job."""

import ctypes
import hashlib
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tarfile
import time
from pathlib import Path
from urllib.parse import urlparse

BASE = os.environ["JOB_URL"]
TOKEN = os.environ["JOB_TOKEN"]
PORT_FILE = Path(__file__).resolve().with_name("callback-port")


def transfer(route, *args):
    for attempt in range(30):
        base = BASE
        if PORT_FILE.exists():
            port = int(PORT_FILE.read_text().strip())
            if not 20000 <= port < 60000:
                raise ValueError("Invalid callback port")
            base = f"http://127.0.0.1:{port}" + urlparse(BASE).path
        command = [
            "curl",
            "-fsS",
            "--connect-timeout",
            "15",
            "--max-time",
            "240",
            "-H",
            "Authorization: Bearer " + TOKEN,
            *args,
            base + "/" + route,
        ]
        try:
            return subprocess.check_output(command)
        except subprocess.CalledProcessError as exc:
            if exc.returncode not in {5, 6, 7, 18, 28, 35, 52, 55, 56} or attempt == 29:
                raise
            time.sleep(min(15, 2 ** min(attempt, 4)))


def report(phase, message="", iteration=0, **metrics):
    transfer(
        "event",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        json.dumps(
            {
                "phase": phase,
                "message": message[-2000:],
                "iteration": iteration,
                **metrics,
            }
        ),
    )


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for part in iter(lambda: f.read(1024 * 1024), b""):
            h.update(part)
    return h.hexdigest()


def upload(name, path):
    checksum = digest(path)
    for attempt in range(5):
        try:
            transfer(
                name,
                "-X",
                "PUT",
                "-H",
                "X-SHA256: " + checksum,
                "--upload-file",
                str(path),
            )
            return
        except subprocess.CalledProcessError:
            if attempt == 4:
                raise
            time.sleep(2**attempt)


def prepare(cmd, stage):
    report("preparing", stage)
    with open("prepare.log", "w+b") as output:
        result = subprocess.run(
            cmd, stdout=output, stderr=subprocess.STDOUT, check=False
        )
        if result.returncode:
            output.seek(0, 2)
            output.seek(max(0, output.tell() - 1500))
            raise RuntimeError(
                stage + " failed: " + output.read().decode(errors="replace")
            )


def main():
    imitation_script = Path.cwd() / "imitation.py"
    spec = json.loads(transfer("spec"))
    report("preparing", "Preparing verified training bundle")
    archive = Path("project.tar.gz")
    if not archive.is_file() or digest(archive) != spec["bundle"]:
        transfer("bundle", "-o", str(archive))
    if digest(archive) != spec["bundle"]:
        raise RuntimeError("Training bundle checksum mismatch")
    project = Path("project").resolve()
    project.mkdir(exist_ok=True)
    with tarfile.open(archive) as tar:
        for member in tar.getmembers():
            target = (project / member.name).resolve()
            if (target != project and project not in target.parents) or not (
                member.isfile() or member.isdir()
            ):
                raise RuntimeError("Unsupported training archive entry")
        tar.extractall(project)
    os.chdir(project)
    # Select the wheel transport without changing the locked versions or SHA256s.
    os.environ.setdefault("UV_NATIVE_TLS", "true")
    os.environ.setdefault("UV_HTTP_TIMEOUT", "120")
    mirror = os.environ.get("WHEEL_MIRROR")
    if mirror:
        host = urlparse(mirror).hostname
        if not host or urlparse(mirror).scheme != "https":
            raise ValueError("Wheel mirror must use HTTPS")
        if mirror.rstrip("/").endswith("/packages"):
            os.environ["PIP_INDEX_URL"] = (
                mirror.rstrip("/").rsplit("/", 1)[0] + "/simple"
            )
        bypass = os.environ.get("NO_PROXY", "127.0.0.1,localhost") + "," + host
        os.environ.update(NO_PROXY=bypass, no_proxy=bypass)
        lock = Path("uv.lock")
        lock.write_text(
            lock.read_text().replace(
                "https://files.pythonhosted.org/packages/", mirror.rstrip("/") + "/"
            )
        )

    try:
        ctypes.CDLL("libEGL.so.1")
    except OSError:
        os.environ["DEBIAN_FRONTEND"] = "noninteractive"
        prepare(
            ["apt-get", "-o", "Acquire::Retries=2", "update", "-qq"],
            "Preparing EGL for MuJoCo",
        )
        prepare(
            ["apt-get", "-y", "--no-install-recommends", "install", "libegl1"],
            "Installing EGL for MuJoCo",
        )

    if not shutil.which("uv"):
        prepare([sys.executable, "-m", "pip", "install", "uv==0.8.19"], "Installing uv")
    uv = ["uv", "run", "--locked", "--python", "3.12"]
    prepare(
        uv
        + [
            "python",
            "-c",
            "import torch; assert torch.cuda.is_available(), 'CUDA unavailable'",
        ],
        "Installing locked dependencies and checking CUDA",
    )
    if spec.get("trainer") in ("behavior-cloning-v1", "reference-transfer-v1"):
        os.environ["IMITATION_SPEC"] = json.dumps(spec)
        prepare(
            uv + ["python", str(imitation_script)], "Starting the imitation learner"
        )
        return
    job = BASE.rsplit("/", 1)[-1]
    cmd = uv + [
        "train",
        spec["task"],
        "--env.scene.num-envs",
        str(spec["environments"]),
        "--agent.max-iterations",
        str(spec["iterations"]),
        "--agent.save-interval",
        str(min(50, spec["iterations"])),
        "--agent.seed",
        "1",
        "--agent.experiment-name",
        "studio",
        "--agent.run-name",
        job,
        "--agent.logger",
        "tensorboard",
    ]
    if spec.get("parent_job"):
        checkpoint = Path("logs/rsl_rl/studio/parent/model.pt")
        checkpoint.parent.mkdir(parents=True, exist_ok=True)
        transfer("parent-checkpoint", "-o", str(checkpoint))
        if digest(checkpoint) != spec["checkpoint_sha"]:
            raise RuntimeError("Parent checkpoint checksum mismatch")
        cmd.extend(
            [
                "--agent.resume",
                "True",
                "--agent.load-run",
                "parent",
                "--agent.load-checkpoint",
                "model.pt",
            ]
        )
    report("preparing", "CUDA verified; launching training")
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        env={**os.environ, "PYTHONUNBUFFERED": "1"},
    )
    logs = Path("logs/rsl_rl/studio")
    last_checkpoint = None
    first_index = None
    last_report = 0
    iteration = 0
    metrics = {}
    with Path("train.log").open("w") as log:
        for line in proc.stdout:
            log.write(line)
            if "[INFO] Training with: device=cuda" in line:
                report("training", "GPU trainer started")
            match = re.search(r"Learning iteration\s+(\d+)", line)
            if match:
                index = int(match[1])
                if first_index is None:
                    first_index = index
                iteration = index - first_index + 1
                metrics = {}
            key, _, value = line.strip().partition(":")
            if key in ("Mean reward", "Mean episode length"):
                number = float(value.strip())
                if math.isfinite(number):
                    metrics["reward" if key == "Mean reward" else "episode_length"] = (
                        number
                    )
            if key == "Iteration time" and iteration == 1:
                seconds = re.fullmatch(r"([0-9]+(?:[.][0-9]+)?)s", value.strip())
                if seconds:
                    metrics["first_iteration_seconds"] = float(seconds[1])
            if key == "ETA" and (
                time.monotonic() - last_report > 3 or iteration == spec["iterations"]
            ):
                report(
                    "training",
                    "Learning iteration " + str(iteration),
                    iteration,
                    eta=value.strip(),
                    **metrics,
                )
                log.flush()
                last_report = time.monotonic()
                checkpoints = sorted(
                    logs.glob("*" + job + "/model_*.pt"),
                    key=lambda x: int(x.stem.split("_")[-1]),
                )
                # The preceding file is closed even if the latest is still being written.
                if len(checkpoints) > 1 and checkpoints[-2] != last_checkpoint:
                    upload("checkpoint.pt", checkpoints[-2])
                    last_checkpoint = checkpoints[-2]
    if proc.wait() != 0:
        raise RuntimeError(Path("train.log").read_text(errors="replace")[-1200:])
    files = list(logs.glob("*" + job + "/model_*.pt"))
    if not files:
        raise RuntimeError("Training returned no checkpoint")
    checkpoint = max(files, key=lambda p: int(p.stem.split("_")[-1]))
    report("saving", "Saving checkpoint", spec["iterations"])
    upload("checkpoint.pt", checkpoint)
    export = subprocess.run(
        uv
        + [
            "scripts/export.py",
            spec["task"],
            "--checkpoint-file",
            str(checkpoint.resolve()),
            "--onnx-file",
            str(Path("policy.onnx").resolve()),
        ],
        check=False,
    )
    if export.returncode:
        report("failed", "Checkpoint saved; ONNX export failed", spec["iterations"])
        return
    upload("policy.onnx", Path("policy.onnx"))
    report("completed", "Checkpoint and ONNX verified", spec["iterations"])


if __name__ == "__main__":
    try:
        main()
    except (
        OSError,
        ValueError,
        KeyError,
        RuntimeError,
        tarfile.TarError,
        subprocess.SubprocessError,
    ) as exc:
        # CalledProcessError may contain the callback token in curl arguments.
        message = (
            ("Subprocess exited " + str(exc.returncode))
            if isinstance(exc, subprocess.CalledProcessError)
            else str(exc)
        )
        report("failed", message.replace(TOKEN, "[redacted]"))
        sys.exit(1)
