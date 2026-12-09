import unittest

import test_service
from demonstrations import VERSION


class ReferenceBoundary(unittest.TestCase):
    setUp = test_service.Flow.setUp
    tearDown = test_service.Flow.tearDown

    def test_rejects_unverified_reference_bytes(self):
        frame = {"phase": "walk", "obs": [0.0] * 61, "action": [0.0] * 14}
        episode = {
            "initial": [0.0] * 21,
            "frames": [{**frame, "tick": i} for i in range(32)],
        }
        payload = {
            "version": VERSION,
            "task": "walk",
            "episodes": [{**episode, "seed": 5}, {**episode, "seed": 11}],
            "references": {"walk": "YmFk"},
        }
        self.assertEqual(
            self.c.post(
                "/v1/demonstrations", json=payload, headers=self.auth
            ).status_code,
            422,
        )
