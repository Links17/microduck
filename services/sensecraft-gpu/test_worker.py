import tempfile
import unittest
from pathlib import Path

from fastapi.testclient import TestClient

from service import Service, create_app
from worker import Rejected, Scheduler


class Provider:
    def __init__(self):
        self.calls = []
        self.status = "running"
        self.create = None

    def call(self, action, args, method="POST"):
        self.calls.append(action)
        if action == "create":
            self.requested_image = args["image_uuid"]
            if isinstance(self.create, Exception):
                raise self.create
            return self.create
        if action == "snapshot":
            return {"usage_info": {"download_image_progress": 0.904}}
        if action == "status":
            return self.status
        if action == "power_off":
            self.status = "shutdown"

    def find(self, name):
        return "pro-found"


class Lifecycle(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        path = root / "bundle"
        path.write_bytes(b"bundle")
        self.s = Service(
            root,
            path,
            ["walk"],
            ["gpu"],
            {"owner": "a" * 32},
            "k" * 32,
            "accepted-base",
        )
        self.p = Provider()
        self.w = Scheduler(self.s, self.p, "image", 7823, 3600)
        self.job = (
            TestClient(create_app(self.s))
            .post(
                "/v1/jobs",
                headers={"Authorization": "Bearer " + "a" * 32},
                json={
                    "task": "walk",
                    "gpu": "gpu",
                    "environments": 1,
                    "iterations": 1,
                    "key": "12345678",
                },
            )
            .json()["id"]
        )

    def tick(self):
        self.w.tick(self.s.job(self.job))

    def test_cancel_after_lost_create_response_releases_exact_instance(self):
        self.p.create = TimeoutError()
        with self.assertRaises(TimeoutError):
            self.tick()
        self.s.update(self.job, phase="cancelled")
        self.tick()
        self.tick()
        self.tick()
        self.assertEqual(
            self.p.calls, ["create", "status", "power_off", "status", "release"]
        )
        self.assertEqual(self.s.job(self.job)["resource"], "released")

    def test_new_deployment_keeps_queued_jobs_on_their_submitted_image(self):
        self.w.image = "next-base"
        self.tick()
        self.assertEqual(self.p.requested_image, "accepted-base")

    def test_stock_conflict_is_bounded(self):
        self.p.create = Rejected(
            "InternalError: 当前算力规格暂无库存, 请修改配置或稍等再试"
        )
        for _ in range(3):
            self.tick()
            self.s.update(self.job, retry_at=0)
        self.assertEqual(self.p.calls, ["create"] * 3)
        self.assertEqual(self.s.job(self.job)["phase"], "failed")

    def test_allocated_gpu_reports_its_image_transfer_before_training(self):
        self.p.create = "pro-test"
        self.tick()
        self.p.status = "creating"
        self.tick()
        row = self.s.job(self.job)
        self.assertEqual((row["phase"], row["message"]), ("loading_image", "90.4%"))
