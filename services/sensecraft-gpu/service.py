"""Authenticated Studio API and scoped callbacks for one AutoDL training attempt."""

import hashlib
import hmac
import json
import os
import secrets
import sqlite3
import tempfile
import time
import uuid
from contextlib import closing
from pathlib import Path

import anyio
from fastapi import FastAPI, Header, HTTPException, Request
from fastapi.responses import FileResponse
from pydantic import BaseModel, Field

from plans import require_plan
from plans import routes as plan_routes

FILES = ("checkpoint.pt", "policy.onnx")
TERMINAL = ("completed", "failed", "cancelled")


class Spec(BaseModel):
    plan_id: str | None = Field(default=None, pattern=r"^[0-9a-f]{64}$")
    key: str = Field(min_length=8, max_length=100)
    task: str
    gpu: str
    iterations: int = Field(ge=1, le=100000)
    environments: int = Field(ge=1, le=32768)


class Event(BaseModel):
    phase: str
    reward: float | None = Field(default=None, allow_inf_nan=False)
    episode_length: float | None = Field(default=None, allow_inf_nan=False)
    first_iteration_seconds: float | None = Field(
        default=None, ge=0, allow_inf_nan=False
    )
    eta: str | None = Field(default=None, max_length=30)
    iteration: int = Field(default=0, ge=0)
    message: str = Field(default="", max_length=2000)


class Service:
    def __init__(self, root, bundle, tasks, gpus, tokens, secret, image):
        self.image = image
        self.root, self.bundle = Path(root), Path(bundle)
        self.tasks, self.gpus, self.tokens, self.secret = tasks, gpus, tokens, secret
        self.root.mkdir(parents=True, exist_ok=True)
        with self.bundle.open("rb") as f:
            self.digest = hashlib.file_digest(f, "sha256").hexdigest()
        with closing(self.db()) as db:
            db.executescript("""
            PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS jobs(
              id TEXT PRIMARY KEY, owner TEXT NOT NULL, key TEXT NOT NULL, spec TEXT NOT NULL,
              phase TEXT NOT NULL DEFAULT 'queued', instance TEXT, resource TEXT DEFAULT 'none',
              iteration INTEGER DEFAULT 0, message TEXT DEFAULT '', created REAL NOT NULL,
              attempts INTEGER DEFAULT 0, retry_at REAL DEFAULT 0, UNIQUE(owner,key));
            CREATE TABLE IF NOT EXISTS instances(
              owner TEXT NOT NULL, gpu TEXT NOT NULL, image TEXT NOT NULL, uuid TEXT NOT NULL UNIQUE,
              PRIMARY KEY(owner,gpu,image));
            CREATE TABLE IF NOT EXISTS startup(job TEXT PRIMARY KEY,trainer_started_ms INTEGER,
              first_iteration_ms INTEGER,first_iteration_seconds REAL);
            CREATE TABLE IF NOT EXISTS plans(id TEXT PRIMARY KEY,owner TEXT NOT NULL,goal TEXT NOT NULL,task TEXT,bundle TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS plans_owner ON plans(owner);
            CREATE TABLE IF NOT EXISTS samples(job TEXT,iteration INTEGER,reward REAL,episode_length REAL,eta TEXT,
              PRIMARY KEY(job,iteration));
            CREATE TABLE IF NOT EXISTS artifacts(job TEXT,name TEXT,sha TEXT,size INTEGER,
              PRIMARY KEY(job,name));
            """)

    def db(self):
        conn = sqlite3.connect(self.root / "jobs.db", timeout=10)
        conn.row_factory = sqlite3.Row
        return conn

    def user(self, auth):
        for user, token in self.tokens.items():
            if secrets.compare_digest(auth, "Bearer " + token):
                return user
        raise HTTPException(401, "Invalid Studio token")

    def capability(self, job):
        return hmac.new(self.secret.encode(), job.encode(), hashlib.sha256).hexdigest()

    def job(self, job):
        with closing(self.db()) as db:
            row = db.execute("SELECT * FROM jobs WHERE id=?", (job,)).fetchone()
        if not row:
            raise HTTPException(404)
        return dict(row)

    def update(self, job, **fields):
        with closing(self.db()) as db, db:
            db.execute(
                "UPDATE jobs SET " + ",".join(k + "=?" for k in fields) + " WHERE id=?",
                (*fields.values(), job),
            )

    def view(self, row):
        spec = json.loads(row["spec"])
        spec.pop("image", None)
        with closing(self.db()) as db:
            artifacts = [
                dict(a)
                for a in db.execute(
                    "SELECT name,sha,size FROM artifacts WHERE job=?", (row["id"],)
                )
            ]
        return {
            **spec,
            **{k: row[k] for k in ("id", "phase", "resource", "iteration", "message")},
            "artifacts": artifacts,
            "created_ms": round(1000 * row["created"]),
        }

    def agent(self, job, auth):
        if not secrets.compare_digest(auth, "Bearer " + self.capability(job)):
            raise HTTPException(401)
        row = self.job(job)
        if row["phase"] in TERMINAL:
            raise HTTPException(409, row["phase"])
        return row


def create_app(s):
    app = FastAPI(title="SenseCraft GPU")
    app.include_router(plan_routes(s))

    def owned(job, auth):
        owner = s.user(auth)
        row = s.job(job)
        if row["owner"] != owner:
            raise HTTPException(404)
        return row

    @app.get("/v1/catalog")
    def catalog(authorization: str = Header()):
        s.user(authorization)
        return {"tasks": s.tasks, "gpus": s.gpus, "bundle": s.digest}

    @app.post("/v1/jobs")
    def submit(spec: Spec, authorization: str = Header()):
        owner = s.user(authorization)
        submitted = spec.model_dump(exclude={"key"}, exclude_none=True)
        data = json.dumps(
            {**submitted, "bundle": s.digest, "image": s.image}, sort_keys=True
        )
        with closing(s.db()) as db, db:
            db.execute("BEGIN IMMEDIATE")
            existing = db.execute(
                "SELECT 1 FROM jobs WHERE owner=? AND key=?", (owner, spec.key)
            ).fetchone()
            if not existing:
                if spec.task not in s.tasks or spec.gpu not in s.gpus:
                    raise HTTPException(422, "Unknown task or GPU")
                if spec.plan_id:
                    require_plan(db, owner, spec.plan_id, spec.task, s.digest)
            db.execute(
                "INSERT OR IGNORE INTO jobs(id,owner,key,spec,created) VALUES(?,?,?,?,?)",
                (uuid.uuid4().hex, owner, spec.key, data, time.time()),
            )
            row = db.execute(
                "SELECT * FROM jobs WHERE owner=? AND key=?", (owner, spec.key)
            ).fetchone()
            stored = json.loads(row["spec"])
            if stored.get("plan_id") != spec.plan_id or any(
                stored.get(key) != value for key, value in submitted.items()
            ):
                raise HTTPException(
                    409, "Submission key already used with different parameters"
                )
        return s.view(row)

    @app.get("/v1/jobs")
    def jobs(authorization: str = Header()):
        owner = s.user(authorization)
        with closing(s.db()) as db:
            return [
                s.view(r)
                for r in db.execute(
                    "SELECT * FROM jobs WHERE owner=? ORDER BY created DESC", (owner,)
                )
            ]

    @app.get("/v1/jobs/{job}")
    def inspect(job: str, authorization: str = Header()):
        detail = s.view(owned(job, authorization))
        with closing(s.db()) as db:
            timing = db.execute(
                "SELECT trainer_started_ms,first_iteration_ms,first_iteration_seconds FROM startup WHERE job=?",
                (job,),
            ).fetchone()
            detail["startup"] = dict(timing) if timing else {}
            detail["samples"] = [
                dict(r)
                for r in reversed(
                    db.execute(
                        "SELECT iteration,reward,episode_length,eta FROM samples WHERE job=? ORDER BY iteration DESC LIMIT 200",
                        (job,),
                    ).fetchall()
                )
            ]
        return detail

    @app.post("/v1/jobs/{job}/cancel")
    def cancel(job: str, authorization: str = Header()):
        owned(job, authorization)
        with closing(s.db()) as db, db:
            db.execute(
                "UPDATE jobs SET phase='cancelled' WHERE id=? AND phase NOT IN ('completed','failed','cancelled')",
                (job,),
            )
        return s.view(s.job(job))

    @app.get("/v1/jobs/{job}/{name}")
    def download(job: str, name: str, authorization: str = Header()):
        row = owned(job, authorization)
        artifact = next(
            (a for a in s.view(row)["artifacts"] if a["name"] == name), None
        )
        if not artifact:
            raise HTTPException(404)
        return FileResponse(
            s.root / job / artifact["sha"],
            filename=name,
            headers={"X-SHA256": artifact["sha"]},
        )

    @app.get("/agent/{job}/spec")
    def spec(job: str, authorization: str = Header()):
        return json.loads(s.agent(job, authorization)["spec"])

    @app.get("/agent/{job}/bundle")
    def bundle(job: str, authorization: str = Header()):
        if json.loads(s.agent(job, authorization)["spec"])["bundle"] != s.digest:
            raise HTTPException(409, "Training bundle changed")
        return FileResponse(s.bundle)

    @app.post("/agent/{job}/event")
    def event(job: str, event: Event, authorization: str = Header()):
        row = s.agent(job, authorization)
        if event.phase not in (
            "preparing",
            "training",
            "saving",
            "completed",
            "failed",
        ):
            raise HTTPException(422)
        if event.phase == "completed" and not any(
            a["name"] == "checkpoint.pt" for a in s.view(row)["artifacts"]
        ):
            raise HTTPException(409, "Missing checkpoint")
        with closing(s.db()) as db, db:
            changed = db.execute(
                "UPDATE jobs SET phase=?,iteration=max(iteration,?),message=? WHERE id=? AND phase NOT IN ('completed','failed','cancelled')",
                (event.phase, event.iteration, event.message, job),
            ).rowcount
            if not changed:
                raise HTTPException(409)
            if event.phase == "training":
                stamp = round(time.time() * 1000)
                db.execute(
                    "INSERT OR IGNORE INTO startup(job,trainer_started_ms) VALUES(?,?)",
                    (job, stamp),
                )
                if event.iteration == 1 and event.first_iteration_seconds is not None:
                    db.execute(
                        "UPDATE startup SET first_iteration_ms=?,first_iteration_seconds=? WHERE job=? AND first_iteration_ms IS NULL",
                        (stamp, event.first_iteration_seconds, job),
                    )
            if event.reward is not None:
                db.execute(
                    "INSERT OR REPLACE INTO samples VALUES(?,?,?,?,?)",
                    (
                        job,
                        event.iteration,
                        event.reward,
                        event.episode_length,
                        event.eta,
                    ),
                )
        return {"ok": True}

    @app.put("/agent/{job}/{name}")
    async def upload(
        job: str,
        name: str,
        request: Request,
        authorization: str = Header(),
        x_sha256: str = Header(),
    ):
        s.agent(job, authorization)
        if name not in FILES:
            raise HTTPException(404)
        directory = s.root / job
        directory.mkdir(exist_ok=True)
        digest = hashlib.sha256()
        size = 0
        with tempfile.NamedTemporaryFile(dir=directory, delete=False) as f:
            tmp = Path(f.name)
        try:
            async with await anyio.open_file(tmp, "wb") as f:
                async for chunk in request.stream():
                    size += len(chunk)
                    if size > 2**30:
                        raise HTTPException(413)
                    digest.update(chunk)
                    await f.write(chunk)
            if not size or digest.hexdigest() != x_sha256:
                raise HTTPException(422, "Artifact checksum mismatch")
            with closing(s.db()) as db, db:
                db.execute("BEGIN IMMEDIATE")
                phase = db.execute(
                    "SELECT phase FROM jobs WHERE id=?", (job,)
                ).fetchone()[0]
                if phase in TERMINAL:
                    raise HTTPException(409, phase)
                os.replace(tmp, directory / x_sha256)
                db.execute(
                    "INSERT OR REPLACE INTO artifacts VALUES(?,?,?,?)",
                    (job, name, x_sha256, size),
                )
        finally:
            tmp.unlink(missing_ok=True)
        return {"sha": x_sha256, "size": size}

    return app


def configured():
    tokens = json.loads(os.environ["STUDIO_TOKENS"])
    if (
        not tokens
        or min(map(len, tokens.values())) < 32
        or len(os.environ["AGENT_SECRET"]) < 32
    ):
        raise ValueError("Configure separate high-entropy Studio and agent credentials")
    return Service(
        os.getenv("DATA_DIR", "data"),
        os.environ["TRAINING_BUNDLE"],
        os.environ["TRAINING_TASKS"].split(","),
        os.environ["GPU_SPECS"].split(","),
        tokens,
        os.environ["AGENT_SECRET"],
        os.environ["AUTODL_IMAGE_UUID"],
    )
