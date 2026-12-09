import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

from service import Service, create_app
from worker import Rejected, Scheduler


class Provider:
    def __init__(self):
        self.calls = []
        self.status = "running"
        self.create = "pro-test"
        self.progress = 0.904
        self.found = "pro-found"
        self.allocation = None

    def call(self, action, args, method="POST"):
        self.calls.append(action)
        if action == "create":
            self.allocation = args.copy()
            if isinstance(self.create, Exception):
                raise self.create
            return self.create
        if action == "snapshot":
            return {"usage_info": {"download_image_progress": self.progress}}
        if action == "status":
            return self.status
        if action == "power_off":
            self.status = "shutdown"

    def exists(self, instance):
        return self.found is not None

    def find(self, name):
        return self.found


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

    def test_cancel_after_lost_create_response_parks_exact_instance(self):
        self.p.create = TimeoutError()
        with self.assertRaises(TimeoutError):
            self.tick()
        self.s.update(self.job, phase="cancelled")
        self.tick()
        self.tick()
        self.tick()
        self.assertEqual(self.p.calls, ["create", "status", "power_off", "status"])
        self.assertEqual(self.s.job(self.job)["resource"], "parked")

    def test_same_owner_gpu_and_image_boots_parked_instance(self):
        self.tick()
        self.s.update(self.job, phase="completed")
        self.tick()
        self.tick()
        self.assertEqual(self.s.job(self.job)["resource"], "parked")
        second = self.submit_followup()
        self.w.tick(self.s.job(second))
        self.w.tick(self.s.job(second))
        self.assertEqual(self.p.calls.count("create"), 1)
        self.assertEqual(self.p.calls.count("power_on"), 1)
        self.assertEqual(self.s.job(second)["instance"], "pro-test")
        self.assertNotIn("release", self.p.calls)

    def test_other_users_gpus_and_images_do_not_claim_the_instance(self):
        self.tick()
        self.s.update(self.job, phase="completed")
        self.tick()
        self.tick()
        second = self.submit_followup()
        row = self.s.job(second)
        for changes in (
            {"owner": "other"},
            {"spec": json.dumps({"gpu": "other", "image": "accepted-base"})},
            {"spec": json.dumps({"gpu": "gpu", "image": "new-base"})},
        ):
            self.assertFalse(self.w.claim_parked({**row, **changes}))

    def test_expired_parked_instance_is_replaced_after_inventory_confirmation(self):
        self.tick()
        self.s.update(self.job, phase="completed")
        self.tick()
        self.tick()
        second = self.submit_followup()
        self.p.found = None
        self.w.tick(self.s.job(second))
        self.w.tick(self.s.job(second))
        self.assertIsNone(self.s.job(second)["instance"])
        self.p.create = "pro-new"
        self.w.tick(self.s.job(second))
        self.assertEqual(self.s.job(second)["instance"], "pro-new")

    def test_worker_restarts_after_wake_without_another_create_or_power_on(self):
        self.tick()
        self.s.update(self.job, phase="completed")
        self.tick()
        self.tick()
        second = self.submit_followup()
        self.w.tick(self.s.job(second))
        self.w.tick(self.s.job(second))
        self.p.status = "running"
        restarted = Scheduler(self.s, self.p, "image", 7823, 3600)
        restarted.tick(self.s.job(second))
        self.assertEqual(self.s.job(second)["resource"], "allocated")
        self.assertEqual(self.p.calls.count("create"), 1)
        self.assertEqual(self.p.calls.count("power_on"), 1)

    def submit_followup(self):
        response = TestClient(create_app(self.s)).post(
            "/v1/jobs",
            headers={"Authorization": "Bearer " + "a" * 32},
            json={
                "task": "walk",
                "gpu": "gpu",
                "environments": 2,
                "iterations": 2,
                "key": "followup-key",
            },
        )
        response.raise_for_status()
        return response.json()["id"]

    def test_new_deployment_keeps_queued_jobs_on_their_submitted_image(self):
        self.w.image = "next-base"
        self.tick()
        self.assertEqual(self.p.allocation["image_uuid"], "accepted-base")
        self.assertEqual(self.p.allocation["req_gpu_amount"], 1)
        self.assertEqual(self.p.allocation["expand_system_disk_by_gb"], 0)

    def test_repeated_wake_stock_rejection_waits_on_same_instance(self):
        self.p.status = "shutdown"
        self.s.update(
            self.job,
            instance="pro-test",
            resource="resuming",
            phase="resuming",
            attempts=3,
        )
        original = self.p.call

        def reject(action, args, method="POST"):
            if action == "power_on":
                raise Rejected("当前算力规格暂无库存")
            return original(action, args, method)

        self.p.call = reject
        self.tick()
        row = self.s.job(self.job)
        self.assertEqual((row["phase"], row["instance"]), ("resuming", "pro-test"))
        self.assertGreater(row["retry_at"], 0)

    def test_stock_conflict_is_bounded(self):
        self.p.create = Rejected(
            "InternalError: 当前算力规格暂无库存, 请修改配置或稍等再试"
        )
        for _ in range(3):
            self.tick()
            self.s.update(self.job, retry_at=0)
        self.assertEqual(self.p.calls, ["create"] * 3)
        self.assertEqual(self.s.job(self.job)["phase"], "failed")

    def test_capacity_retry_waits_until_the_reported_retry_time(self):
        self.p.create = Rejected("InternalError: 当前算力规格暂无库存")
        now = self.s.job(self.job)["created"] + 1
        with patch("worker.time.time", return_value=now) as clock:
            self.tick()
            clock.return_value = now + 29
            self.tick()
            self.assertEqual(self.p.calls, ["create"])
            clock.return_value = now + 30
            self.tick()
            self.assertEqual(self.p.calls, ["create", "create"])

    def test_configured_transient_provider_code_is_retried(self):
        with patch.dict(os.environ, {"RETRYABLE_CREATE_CODES": "CapacityBusy"}):
            self.p.create = Rejected("CapacityBusy: try later")
            self.tick()
        self.assertEqual(self.s.job(self.job)["phase"], "queued")

    def test_non_stock_provider_rejection_is_terminal(self):
        self.p.create = Rejected("BadRequest: invalid image")
        self.tick()
        self.assertEqual(self.s.job(self.job)["phase"], "failed")
        self.assertIn("invalid image", self.s.job(self.job)["message"])

    def test_job_keeps_its_full_time_allowance(self):
        deadline = self.s.job(self.job)["created"] + 3600
        with patch("worker.time.time", return_value=deadline) as clock:
            self.tick()
            self.assertEqual(self.s.job(self.job)["resource"], "allocated")
            clock.return_value += 1
            self.tick()
            self.assertEqual(self.s.job(self.job)["phase"], "failed")

    def test_reconcile_lost_release_response_and_skip_released_instances(self):
        self.s.update(
            self.job, phase="completed", resource="releasing", instance="pro-test"
        )
        self.p.found = "pro-test"
        self.p.status = "shutdown"
        self.tick()
        self.assertEqual(self.p.calls, ["status", "release"])
        self.s.update(self.job, resource="releasing")
        self.p.found = None
        self.tick()
        self.tick()
        self.assertEqual(self.s.job(self.job)["resource"], "released")
        self.assertEqual(self.p.calls, ["status", "release"])

    def test_cancel_before_allocation_makes_no_provider_calls(self):
        self.p.found = None
        self.s.update(self.job, phase="cancelled")
        self.tick()
        self.assertEqual(self.s.job(self.job)["resource"], "none")
        self.assertEqual(self.p.calls, [])

    def test_image_status_tracks_transfer_start_and_completion(self):
        self.tick()
        self.p.status = "creating"
        self.p.progress = 0.0
        with patch("worker.time.monotonic", return_value=20) as clock:
            self.tick()
            self.assertEqual(self.s.job(self.job)["message"], "0.0%")
            self.p.progress = 1.0
            clock.return_value = 34
            self.tick()
            self.assertEqual(self.s.job(self.job)["phase"], "loading_image")
            clock.return_value = 35
            self.tick()
            self.assertEqual(self.s.job(self.job)["phase"], "starting")
            self.s.update(self.job, phase="training")
            clock.return_value = 51
            self.tick()
            self.assertEqual(self.p.calls.count("snapshot"), 2)

    def test_allocated_gpu_reports_its_image_transfer_before_training(self):
        self.p.create = "pro-test"
        self.tick()
        self.p.status = "creating"
        self.tick()
        row = self.s.job(self.job)
        self.assertEqual((row["phase"], row["message"]), ("loading_image", "90.4%"))
