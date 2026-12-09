import hashlib
import tempfile
import unittest
from pathlib import Path

from fastapi.testclient import TestClient

from service import Service, create_app


class Flow(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        root = Path(self.temp.name)
        bundle = root / "bundle.tar.gz"
        bundle.write_bytes(b"fixture")
        self.s = Service(
            root,
            bundle,
            ["walk"],
            ["gpu"],
            {"alice": "a" * 40, "bob": "b" * 40},
            "k" * 48,
            "accepted-base",
        )
        self.c = TestClient(create_app(self.s))
        self.auth = {"Authorization": "Bearer " + "a" * 40}
        self.spec = {
            "task": "walk",
            "gpu": "gpu",
            "iterations": 2,
            "environments": 8,
            "key": "12345678-example",
        }

    def tearDown(self):
        self.temp.cleanup()

    def test_training_delivery(self):
        def submit():
            return self.c.post("/v1/jobs", json=self.spec, headers=self.auth)

        job = submit().json()["id"]
        self.s.image = "next-image"
        self.s.digest = "new-bundle"
        self.assertEqual(submit().json()["id"], job)
        self.s.digest = hashlib.sha256(b"fixture").hexdigest()
        self.spec["iterations"] = 3
        self.assertEqual(submit().status_code, 409)
        self.assertEqual(
            self.c.get(
                "/v1/jobs", headers={"Authorization": "Bearer " + "b" * 40}
            ).json(),
            [],
        )
        self.s.update(job, phase="starting")
        agent = {"Authorization": "Bearer " + self.s.capability(job)}
        url = "/agent/" + job
        self.assertEqual(self.c.get(url + "/bundle", headers=agent).content, b"fixture")
        self.assertEqual(
            self.c.post(
                url + "/event",
                json={"phase": "training", "iteration": 1},
                headers=agent,
            ).status_code,
            200,
        )
        for name in ("checkpoint.pt", "policy.onnx"):
            data = name.encode()
            digest = hashlib.sha256(data).hexdigest()
            self.assertEqual(
                self.c.put(
                    url + "/" + name,
                    content=data,
                    headers={**agent, "X-SHA256": "0" * 64},
                ).status_code,
                422,
            )
            self.assertEqual(
                self.c.put(
                    url + "/" + name,
                    content=data,
                    headers={**agent, "X-SHA256": digest},
                ).status_code,
                200,
            )
            self.assertEqual(
                self.c.get("/v1/jobs/" + job + "/" + name, headers=self.auth).content,
                data,
            )
        self.c.post(
            url + "/event", json={"phase": "completed"}, headers=agent
        ).raise_for_status()
        self.assertEqual(
            self.c.get("/v1/jobs", headers=self.auth).json()[0]["phase"], "completed"
        )

    def test_cancellation_while_uploading_keeps_artifact_out_of_library(self):
        job = self.c.post("/v1/jobs", json=self.spec, headers=self.auth).json()["id"]

        def payload():
            yield b"model"
            self.c.post(f"/v1/jobs/{job}/cancel", headers=self.auth).raise_for_status()

        response = self.c.put(
            f"/agent/{job}/policy.onnx",
            content=payload(),
            headers={
                "Authorization": "Bearer " + self.s.capability(job),
                "X-SHA256": hashlib.sha256(b"model").hexdigest(),
            },
        )
        self.assertEqual(response.status_code, 409)
        self.assertEqual(self.s.view(self.s.job(job))["artifacts"], [])

    def test_cloud_metrics_survive_completion_and_match_the_reported_iteration(self):
        job = self.c.post("/v1/jobs", json=self.spec, headers=self.auth).json()["id"]
        agent = {"Authorization": "Bearer " + self.s.capability(job)}
        for reward in [-0.8, 0.1]:
            self.c.post(
                f"/agent/{job}/event",
                json={
                    "phase": "training",
                    "iteration": 1,
                    "reward": reward,
                    "episode_length": 23,
                    "eta": "00:00:01",
                },
                headers=agent,
            ).raise_for_status()
        detail = self.c.get(f"/v1/jobs/{job}", headers=self.auth).json()
        self.assertEqual(
            detail["samples"],
            [{"iteration": 1, "reward": 0.1, "episode_length": 23, "eta": "00:00:01"}],
        )
        self.assertGreater(detail["created_ms"], 0)
