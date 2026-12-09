import unittest

import test_service
from demonstrations import VERSION, WALK


class DemonstrationFlow(unittest.TestCase):
    setUp = test_service.Flow.setUp
    tearDown = test_service.Flow.tearDown

    def test_demo_is_validated_and_pinned_to_its_owner(self):
        frame = {"tick": 0, "phase": "walk", "obs": [0.0] * 61, "action": [0.0] * 14}
        episode = {
            "seed": 7,
            "initial": [0.0] * 21,
            "frames": [{**frame, "tick": t} for t in range(32)],
        }
        data = {
            "version": VERSION,
            "task": "walk",
            "episodes": [episode, {**episode, "seed": 13}],
        }

        def save():
            return self.c.post("/v1/demonstrations", json=data, headers=self.auth)

        dataset = save().json()["id"]
        self.assertEqual(save().json()["id"], dataset)
        data["episodes"][0]["frames"][1]["tick"] = 8
        self.assertEqual(save().status_code, 422)
        spec = {**self.spec, "task": WALK, "demonstration": dataset, "environments": 1}
        bob = {"Authorization": "Bearer " + "b" * 40}
        self.assertEqual(
            self.c.post("/v1/jobs", json=spec, headers=bob).status_code, 404
        )
        job = self.c.post("/v1/jobs", json=spec, headers=self.auth).json()["id"]
        agent = {"Authorization": "Bearer " + self.s.capability(job)}
        self.assertEqual(
            self.c.get(f"/agent/{job}/demonstration", headers=agent).json()["version"],
            VERSION,
        )
