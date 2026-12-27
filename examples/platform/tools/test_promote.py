import hashlib
import hmac
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from promote import proposal
from reviewed import reviewed


class Delivery(unittest.TestCase):
    def setUp(self):
        image = "registry.test/team/orders@sha256:"
        self.old = json.dumps(
            {
                "kind": "Deployment",
                "apiVersion": "apps/v1",
                "metadata": {"name": "orders", "namespace": "shop"},
                "spec": {"template": {"spec": {"containers": [{"name": "web", "image": image + "a" * 64}]}}},
            }
        ).encode()
        self.target = dict(environment="lan", namespace="shop", deployment="orders", container="web")
        artifact = dict(buildId="42", source="c" * 40, image=image + "b" * 64, sbom="sha256:" + "d" * 64)
        self.build = dict(artifact, rollout="Healthy", verified=True)
        self.grant = dict(
            artifact=artifact,
            target=self.target,
            approved=True,
            issued=1,
            expires=100,
            previousSha256=hashlib.sha256(self.old).hexdigest(),
        )

    def test_push_requires_distinct_build_and_release_authorization(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            key = b"local-test-only!" * 2
            (root / "webhook.key").write_bytes(key)
            cfg = dict(
                repository="shop/web",
                ref="refs/heads/main",
                namespaceUid="shop-1",
                policy="v1",
                target=self.target,
                builder="ci",
                reviewer="owner",
            )
            (root / "target.json").write_text(json.dumps(cfg))
            (root / "deployment.json").write_bytes(self.old)
            event = json.dumps(
                dict(ref=cfg["ref"], repository=dict(full_name=cfg["repository"]), after=self.build["source"])
            ).encode()
            header = "sha256=" + hmac.digest(key, event, "sha256").hex()
            build = dict(self.build, repository=cfg["repository"], pushSha256=hashlib.sha256(event).hexdigest())
            grant = dict(
                self.grant,
                policy="v1",
                namespaceUid="shop-1",
                buildSha256=hashlib.sha256(json.dumps(build, sort_keys=True).encode()).hexdigest(),
            )
            for kind, record, role, identity in [
                ("build", build, "builders", "ci"),
                ("release", grant, "reviewers", "owner"),
            ]:
                secret = root / identity
                subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", secret], check=True)
                (root / role).write_text(identity + " " + secret.with_suffix(".pub").read_text())
                path = root / (kind + ".json")
                path.write_text(json.dumps(record))
                subprocess.run(
                    ["ssh-keygen", "-Y", "sign", "-q", "-f", secret, "-n", "litek8s-" + kind, path], check=True
                )
                path.with_suffix(".json.sig").rename(root / (kind + ".sig"))
            expected = proposal(self.old, self.target, build, grant, 10)
            self.assertEqual(reviewed(root, root, event, header, 10), expected)
            with self.assertRaisesRegex(ValueError, "push signature"):
                reviewed(root, root, event + b" ", header, 10)
            (root / "release.json").write_text(json.dumps(dict(grant, expires=101)))
            with self.assertRaisesRegex(ValueError, "untrusted release"):
                reviewed(root, root, event, header, 10)

    def test_local_git_promotion_replay_and_rollback(self):
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "deployment.json"

            def git(*args):
                subprocess.run(
                    [
                        "git",
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=test@example.invalid",
                        "-c",
                        "commit.gpgsign=false",
                        "-c",
                        "core.hooksPath=/dev/null",
                        *args,
                    ],
                    check=True,
                    cwd=directory,
                    stdout=subprocess.DEVNULL,
                )

            git("init", "-q")
            file.write_bytes(self.old)
            git("add", file.name)
            git("commit", "-m", "initial")
            new = proposal(file.read_bytes(), self.target, self.build, self.grant, 10)
            self.assertIn(self.build["image"].encode(), new)
            file.write_bytes(new)
            git("commit", "-am", "reviewed change")
            self.assertEqual(proposal(new, self.target, self.build, self.grant, 11), new)
            git("revert", "--no-edit", "HEAD")
            self.assertEqual(file.read_bytes(), self.old)

    def test_deny_uncertain_and_stale_inputs(self):
        for raw, target, build, now in [
            (self.old, dict(self.target, environment="prod"), self.build, 10),
            (self.old, self.target, dict(self.build, rollout="Inconclusive"), 10),
            (self.old, self.target, dict(self.build, source="b" * 40), 10),
            (self.old, self.target, self.build, 100),
            (self.old + b" ", self.target, self.build, 10),
        ]:
            with self.assertRaises(ValueError):
                proposal(raw, target, build, self.grant, now)
