#!/usr/bin/env python3
"""Check how the Kata comparison records independent and blocking failures."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock


class ReferenceCases(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.output = Path(scratch.name)
        fixture = runpy.run_path(str(Path(__file__).with_name("spec15-kata.py")))["Fixture"]
        self.runner = fixture(SimpleNamespace(output=self.output, image="fixture", kubeconfig="unused",
                                              context="unused", socket="unused", network_policy=True,
                                              metrics=True, storage_class="local"))
        for method in ("preflight", "runtime_class_case", "independent_guests", "memory_subpath",
                       "network", "network_policy", "forwarding", "projection", "restart",
                       "replacement", "metrics", "local_pvc", "teardown", "cleanup"):
            setattr(self.runner, method, Mock())

    def failure(self, message):
        with redirect_stdout(io.StringIO()), self.assertRaisesRegex(RuntimeError, message):
            self.runner.run()
        self.runner.cleanup.assert_called_once()
        return json.loads((self.output / "results.json").read_text())["cases"]

    def test_independent_failures_still_fail_the_run(self):
        self.runner.memory_subpath.side_effect = RuntimeError("empty mount")
        self.runner.forwarding.side_effect = RuntimeError("refused")
        cases = self.failure("memory-subpath.*guest-loopback-forward")
        self.runner.teardown.assert_called_once()
        self.assertEqual(len(cases), 12)
        for name, row in cases.items():
            expected = "failed" if name in ("memory-subpath", "guest-loopback-forward") else "passed"
            self.assertEqual(row["status"], expected, name)

    def test_guest_identity_is_required_before_workflows(self):
        self.runner.independent_guests.side_effect = RuntimeError("missing proof")
        cases = self.failure("missing proof")
        self.assertEqual(cases["independent-guests"]["status"], "failed")
        self.assertEqual(cases["runtime-class"]["status"], "passed")
        self.assertEqual(sum(row["status"] == "blocked" for row in cases.values()), 10)
        self.runner.network.assert_not_called()


if __name__ == "__main__":
    unittest.main()
