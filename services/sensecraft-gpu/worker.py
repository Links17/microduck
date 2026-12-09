"""Single-writer durable AutoDL Pro lifecycle loop."""

import fcntl
import json
import logging
import os
import shlex
import signal
import subprocess
import time
from contextlib import closing
from pathlib import Path

import httpx

from service import TERMINAL, configured

LOG = logging.getLogger("gpu")
RUNNER = Path(__file__).with_name("runner.py").read_text()


class Rejected(Exception):
    pass


class AutoDL:
    def __init__(self, token):
        self.http = httpx.Client(
            base_url="https://api.autodl.com/api/v1/dev/instance/pro/",
            headers={"Authorization": token},
            timeout=25,
        )

    def call(self, action, body, method="POST"):
        response = (
            self.http.get(action, params=body)
            if method == "GET"
            else self.http.post(action, json=body)
        )
        response.raise_for_status()
        result = response.json()
        if result["code"] != "Success":
            raise Rejected(
                str(result["code"]) + ": " + str(result.get("msg", ""))[:250]
            )
        return result["data"]

    def find(self, name):
        page = 1
        while True:
            result = self.call("list", {"page_index": page, "page_size": 100})
            matches = [r["uuid"] for r in result["list"] if r.get("name") == name]
            if len(matches) > 1:
                raise RuntimeError("Ambiguous AutoDL instance name")
            if matches:
                return matches[0]
            if page >= result["max_page"]:
                return None
            page += 1


class Scheduler:
    def __init__(self, store, provider, image, port, deadline):
        self.s, self.p, self.image, self.port, self.deadline = (
            store,
            provider,
            image,
            port,
            deadline,
        )
        self.links = {}
        self.next_snapshot = 0.0

    def tick(self, row):
        job, instance = row["id"], row["instance"]
        name = "scgpu-" + job
        spec = json.loads(row["spec"])
        if (
            row["phase"] not in TERMINAL
            and time.time() - row["created"] > self.deadline
        ):
            self.s.update(job, phase="failed", message="Training time limit reached")
            return
        if row["resource"] == "confirming":
            found = self.p.find(name)
            if found:
                self.s.update(job, instance=found, resource="allocated")
            return
        if row["phase"] in TERMINAL:
            if row["resource"] == "releasing" and not self.p.find(name):
                self.s.update(job, resource="released")
                return
            if instance and row["resource"] != "released":
                args = {"instance_uuid": instance}
                status = self.p.call("status", args, "GET")
                if status in ("shutdown", "stopped", "power_off"):
                    self.s.update(job, resource="releasing")
                    self.p.call("release", args)
                    self.s.update(job, resource="released")
                elif status == "running":
                    self.p.call("power_off", args)
                    self.s.update(job, resource="stopping")
            proc = self.links.pop(job, None)
            if proc and proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            return
        if not instance:
            if time.time() < row["retry_at"]:
                return
            with closing(self.s.db()) as db, db:
                claimed = db.execute(
                    "UPDATE jobs SET resource='confirming',phase='provisioning',attempts=attempts+1 WHERE id=? AND phase NOT IN ('cancelled','failed','completed') AND resource='none'",
                    (job,),
                ).rowcount
            if not claimed:
                return
            try:
                instance = self.p.call(
                    "create",
                    {
                        "req_gpu_amount": 1,
                        "expand_system_disk_by_gb": 0,
                        "gpu_spec_uuid": spec["gpu"],
                        "cuda_v_from": int(os.getenv("CUDA_MIN", "128")),
                        "image_uuid": spec.get("image", self.image),
                        "instance_name": name,
                    },
                )
            except Rejected as exc:
                transient = "暂无库存" in str(exc) or str(exc).split(":")[
                    0
                ] in os.getenv("RETRYABLE_CREATE_CODES", "").split(",")
                with closing(self.s.db()) as db, db:
                    db.execute(
                        "UPDATE jobs SET resource='none',message=?,retry_at=?,phase=CASE WHEN phase='cancelled' THEN phase ELSE ? END WHERE id=?",
                        (
                            str(exc),
                            time.time() + 30,
                            "queued" if transient and row["attempts"] < 2 else "failed",
                            job,
                        ),
                    )
                return
            self.s.update(job, instance=instance, resource="allocated")
            return
        if job in self.links and self.links[job].poll() is None:
            return
        args = {"instance_uuid": instance}
        if self.p.call("status", args, "GET") != "running":
            if (
                row["phase"] in ("provisioning", "starting", "loading_image")
                and time.monotonic() >= self.next_snapshot
            ):
                self.next_snapshot = time.monotonic() + 15
                usage = self.p.call("snapshot", args, "GET").get("usage_info") or {}
                progress = usage.get("download_image_progress")
                phase, message = (
                    ("loading_image", f"{progress:.1%}")
                    if isinstance(progress, (float, int)) and 0 <= progress < 1
                    else ("starting", "")
                )
                with closing(self.s.db()) as db, db:
                    db.execute(
                        "UPDATE jobs SET phase=?,message=? WHERE id=? AND phase IN ('provisioning','starting','loading_image')",
                        (phase, message, job),
                    )
            return
        snap = self.p.call("snapshot", args, "GET")
        self.attach(job, snap)

    def attach(self, job, snap):
        # A loopback-only reverse tunnel lets the GPU reach this API even during local tests.
        # All remote executions are confined to the newly allocated job instance.
        host = snap["proxy_host"]
        if not host.endswith((".autodl.com", ".autodl.cn", ".seetacloud.com")):
            raise ValueError("Unexpected SSH endpoint")
        script = (
            "set -eu\nexport PATH=/root/miniconda3/bin:/root/.local/bin:$PATH\nmkdir -p /root/scgpu/"
            + job
            + "\ncd /root/scgpu/"
            + job
            + "\n"
        )
        script += "cat > runner.py <<'SCGPU_PY'\n" + RUNNER + "\nSCGPU_PY\n"
        script += "if test -r /etc/network_turbo; then source /etc/network_turbo >/dev/null 2>&1 || true; fi\nexport NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost\n"
        script += (
            "export JOB_URL=http://127.0.0.1:17823/agent/"
            + job
            + " JOB_TOKEN="
            + shlex.quote(self.s.capability(job))
            + "\n"
        )
        if os.getenv("WHEEL_MIRROR"):
            script += (
                "export WHEEL_MIRROR=" + shlex.quote(os.environ["WHEEL_MIRROR"]) + "\n"
            )
        script += "if mkdir started 2>/dev/null; then nohup python3 runner.py >runner.log 2>&1 </dev/null & fi\nexec sleep infinity\n"
        command = [
            "sshpass",
            "-e",
            "ssh",
            "-T",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-o",
            "UserKnownHostsFile=" + str(self.s.root / (job + ".hosts")),
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=2",
            "-o",
            "ExitOnForwardFailure=yes",
            "-R",
            "127.0.0.1:17823:127.0.0.1:" + str(self.port),
            "-p",
            str(snap["ssh_port"]),
            "root@" + host,
            "bash -s",
        ]
        proc = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            start_new_session=True,
            text=True,
            stdout=subprocess.DEVNULL,
            env={**os.environ, "SSHPASS": snap["root_password"]},
        )
        self.links[job] = proc
        proc.stdin.write(script)
        proc.stdin.close()


def run():
    s = configured()
    lock = (s.root / "worker.lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    scheduler = Scheduler(
        s,
        AutoDL(os.environ["AUTODL_API_TOKEN"]),
        os.environ["AUTODL_IMAGE_UUID"],
        int(os.getenv("PORT", "7823")),
        int(os.getenv("MAX_JOB_SECONDS", "3600")),
    )
    while True:
        with closing(s.db()) as db:
            rows = db.execute(
                "SELECT * FROM jobs WHERE resource!='released' AND (instance IS NOT NULL OR resource='confirming' OR phase NOT IN ('completed','failed','cancelled')) ORDER BY created"
            ).fetchall()
        # Single-card pilot: drain the current allocation before provisioning the next.
        live = [r for r in rows if r["instance"] or r["resource"] == "confirming"]
        for row in live or rows[:1]:
            try:
                scheduler.tick(row)
            except (
                OSError,
                ValueError,
                KeyError,
                RuntimeError,
                Rejected,
                httpx.HTTPError,
            ) as exc:
                LOG.warning(
                    "job %s reconciliation deferred (%s)", row["id"], type(exc).__name__
                )
        time.sleep(3)


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO)
    run()
