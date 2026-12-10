import tempfile
import unittest
from pathlib import Path

from fastapi.testclient import TestClient

from service import Service, create_app


class TeachingPlans(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        bundle = root / "bundle"
        bundle.write_bytes(b"training bundle")
        self.roll = "Mjlab-Roulade-Flat-MicroDuck"
        self.walk = "Mjlab-Velocity-Flat-MicroDuck"
        self.sit = "Mjlab-SitStand-Flat-MicroDuck"
        self.store = Service(
            root,
            bundle,
            [self.roll, self.walk, self.sit],
            ["gpu"],
            {"a": "a" * 32, "b": "b" * 32},
            "k" * 32,
            "base",
        )
        self.api = TestClient(create_app(self.store))
        self.auth = {"Authorization": "Bearer " + "a" * 32}
        self.other = {"Authorization": "Bearer " + "b" * 32}

    def post(self, route, **data):
        return self.api.post("/v1/" + route, headers=self.auth, json=data)

    def test_resolve_and_save_do_not_allocate_a_gpu(self):
        for goal, task in [
            ("让鸭子在平地翻滚一次", self.roll),
            ("do a forward roll", self.roll),
            ("坐下再站起来", self.sit),
            ("walk forward", self.walk),
            ("翻滚后站起来走一米", "Studio-RollStandWalk-Alpha-v1"),
        ]:
            self.assertEqual(self.post("plans/resolve", goal=goal).json()["task"], task)
        for goal in [
            "动一下",
            "翻滚后站起来走三米",
            "不要翻滚",
            "walk exactly 3 metres",
        ]:
            self.assertIsNone(self.post("plans/resolve", goal=goal).json()["task"])
        first = self.post("plans", goal="翻滚").json()
        # A saved Chinese plan from an earlier deployment must keep its job reference.
        self.assertEqual(
            first["id"],
            "3f82cf794e57fed250baef37d04f5538644a715d0279bc55f6f05c44274f2f9f",
        )
        self.assertEqual(self.post("plans", goal="翻滚").json()["id"], first["id"])
        changed = self.post("plans", goal="向前走").json()
        self.assertNotEqual(first["id"], changed["id"])
        self.assertEqual(len(self.api.get("/v1/plans", headers=self.auth).json()), 2)
        self.assertEqual(self.api.get("/v1/plans", headers=self.other).json(), [])
        self.assertEqual(self.api.get("/v1/jobs", headers=self.auth).json(), [])
        self.store.tasks.remove(self.roll)
        self.assertIsNone(self.post("plans/resolve", goal="翻滚").json()["task"])

    def test_submission_requires_an_owned_compatible_plan(self):
        plan = self.post("plans", goal="翻滚").json()["id"]
        data = {
            "plan_id": plan,
            "task": self.roll,
            "gpu": "gpu",
            "iterations": 2,
            "environments": 8,
            "key": "attempt-01",
        }
        other = self.api.post("/v1/jobs", headers=self.other, json=data)
        self.assertEqual(other.status_code, 404)
        self.assertEqual(
            self.post("jobs", **{**data, "task": self.walk}).status_code, 409
        )
        job = self.post("jobs", **data).json()
        self.assertEqual(job["plan_id"], plan)
        self.assertEqual(job["phase"], "queued")
        self.store.digest = "new-bundle"
        self.assertEqual(self.post("jobs", **data).json()["id"], job["id"])
        self.assertEqual(
            self.post("jobs", **{**data, "key": "attempt-02"}).status_code, 409
        )
        unsupported = self.post("plans", goal="翻滚后走两米").json()["id"]
        self.assertEqual(
            self.post(
                "jobs", **{**data, "plan_id": unsupported, "key": "attempt-03"}
            ).status_code,
            409,
        )
