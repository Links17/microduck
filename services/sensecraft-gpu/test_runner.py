import importlib
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


class CallbackRecovery(unittest.TestCase):
    def test_retry_reads_new_tunnel_without_restarting_the_learner(self):
        with patch.dict(
            os.environ,
            {"JOB_URL": "http://127.0.0.1:17823/agent/fixture", "JOB_TOKEN": "fixture"},
        ):
            runner = importlib.import_module("runner")
        with tempfile.TemporaryDirectory() as directory:
            port = Path(directory) / "callback-port"
            port.write_text("28671")
            calls = []

            def attempt(command):
                calls.append(command[-1])
                if len(calls) == 1:
                    port.write_text("39176")
                    raise runner.subprocess.CalledProcessError(7, command)
                return b"ok"

            with (
                patch.object(runner, "PORT_FILE", port),
                patch.object(runner.subprocess, "check_output", attempt),
                patch.object(runner.time, "sleep"),
            ):
                self.assertEqual(runner.transfer("spec"), b"ok")
            self.assertEqual(
                calls,
                [
                    "http://127.0.0.1:28671/agent/fixture/spec",
                    "http://127.0.0.1:39176/agent/fixture/spec",
                ],
            )
