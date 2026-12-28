import json
import os
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from checkpoint import begin, observe, record
from executor import advance, status
from planner import plan


class Checkpoint(unittest.TestCase):
    def start(self, member, target):
        self.host = dict(
            machineId="machine",
            nodeName="worker",
            revision=1,
            confirmedAt=100,
            online=True,
            membership=member,
            bootId="old",
            desiredOS="v2",
        )

        def accept(cluster, body):
            return dict(clusterId=cluster, request=body, decision="Accept", preview=True, reason="Ready")

        preview = plan(self.host, "move", 42, target, 100, 120, accept)
        return begin(preview, self.host, 100)

    def event(self, **fields):
        return dict(
            machineId="machine",
            nodeName="worker",
            operationId="move",
            generation=42,
            online=True,
            confirmedAt=102,
            decision="Accept",
            **fields,
        )

    def test_lost_acknowledgement_inspects_before_advancing(self):
        state = self.start("standalone", "B")
        event = self.event(phase="Admission", clusterId="B", action="Join", standalone=True)
        calls = []

        def adapter(command, current):
            calls.append((command, current["intent"]))
            if command == "Apply":
                raise TimeoutError
            return dict(intent=current["intent"], result="Observed", event=event)

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            record(path, "machine", lambda _: state)

            def tick():
                return advance(path, "machine", "move", 42, adapter, lambda: 102)

            with self.assertRaises(TimeoutError):
                tick()
            with self.assertRaises(ValueError):
                record(path, "machine", lambda s: observe(s, event, 102))
            with self.assertRaises(ValueError):
                advance(path, "machine", "other", 42, adapter, lambda: 102)
            self.assertEqual(tick()["phase"], "Enrollment")
            self.assertEqual([c[0] for c in calls], ["Apply", "Inspect"])
            self.assertEqual(calls[0][1], calls[1][1])

    def test_competing_managers_share_one_dispatch(self):
        state = self.start("standalone", "B")
        calls = []

        def adapter(action, current):
            calls.append(action)
            event = self.event(phase="Admission", clusterId="B", action="Join", standalone=True)
            return dict(intent=current["intent"], result="Observed", event=event)

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            record(path, "machine", lambda _: state)
            old = status(path, "machine", "move", 42)

            def attempt():
                try:
                    return advance(
                        path, "machine", "move", 42, adapter, lambda: 102, expected=old["revision"]
                    )["phase"]
                except ValueError as exc:
                    self.assertIn("checkpoint changed", str(exc))
                    return "stale"

            with ThreadPoolExecutor(max_workers=2) as pool:
                results = [pool.submit(attempt) for _ in range(2)]
                self.assertCountEqual([f.result() for f in results], ["Enrollment", "stale"])
            self.assertEqual(attempt(), "stale")
            self.assertEqual(calls, ["Apply"])
            self.assertNotEqual(status(path, "machine", "move", 42)["revision"], old["revision"])
            with self.assertRaisesRegex(ValueError, "different owner"):
                status(path, "machine", "other", 42)

    def test_fenced_retry_invalidates_prior_revision_even_in_same_tick(self):
        state = self.start("standalone", "B")
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            record(path, "machine", lambda _: state)

            def adapter(action, current):
                result = "Unknown" if action == "Apply" else "NotApplied"
                return dict(
                    intent=current["intent"], result=result, online=True, confirmedAt=100, fenced=True
                )

            def tick(expected):
                return advance(path, "machine", "move", 42, adapter, lambda: 100, expected=expected)

            start = status(path, "machine", "move", 42)
            tick(start["revision"])
            pending = status(path, "machine", "move", 42)
            self.assertIn("intent", pending["state"])
            tick(pending["revision"])
            with self.assertRaisesRegex(ValueError, "checkpoint changed"):
                tick(start["revision"])
            self.assertEqual(tick(status(path, "machine", "move", 42)["revision"])["dispatch"], 2)

    def test_fenced_absence_required_for_retry(self):
        state = self.start("standalone", "B")
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            record(path, "machine", lambda _: state)
            actions = []

            def tick(result, fenced=False, confirmed=102):
                def call(action, current):
                    actions.append(action)
                    return dict(
                        intent=current["intent"],
                        result=result,
                        online=True,
                        confirmedAt=confirmed,
                        fenced=fenced,
                    )

                return advance(path, "machine", "move", 42, call, lambda: 102)

            first = tick("Unknown")
            with self.assertRaises(ValueError):
                tick("NotApplied")
            with self.assertRaises(ValueError):
                tick("NotApplied", True, 101)
            self.assertEqual(first, tick("Unknown"))
            self.assertNotIn("intent", tick("NotApplied", True))
            self.assertEqual(tick("Unknown")["intent"], first["intent"])
            self.assertEqual(actions, ["Apply", "Inspect", "Inspect", "Inspect", "Inspect", "Apply"])

    def test_move_resumes_without_duplicate_enrollment(self):
        state = self.start(dict(clusterId="A", nodeUid="old"), "B")
        drain = self.event(
            phase="Drain",
            clusterId="A",
            nodeUid="old",
            cordoned=True,
            drained=True,
            replacementsReady=True,
            storageSafe=True,
        )
        release = self.event(
            phase="Release",
            clusterId="A",
            nodeUid="old",
            agentStopped=True,
            credentialsRevoked=True,
            registrationRemoved=True,
            routesRemoved=True,
            volumesDetached=True,
            dataIsolated=True,
        )
        admission = self.event(phase="Admission", clusterId="B", action="Join", standalone=True)
        enrollment = self.event(
            phase="Enrollment",
            clusterId="B",
            nodeUid="new",
            role="worker",
            ready=True,
            runtimeReady=True,
            networkReady=True,
            policyReady=True,
        )
        for event in (
            release,
            admission,
            enrollment,
            dict(drain, decision="Warn"),
            dict(drain, generation=41),
        ):
            with self.assertRaises(ValueError):
                observe(state, event, 102)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            record(path, "machine", lambda _: state)
            for event in (drain, release, admission, enrollment):

                def advance(current):
                    return observe(current, event, 102)

                state = record(path, "machine", advance)
                self.assertEqual(state, record(path, "machine", advance))
            self.assertEqual(state["phase"], "Complete")
            self.assertEqual(len(state["history"]), 4)
            self.assertEqual(state, json.loads(next(path.glob("*.json")).read_text()))

    def test_hold_during_partition_or_competing_plan(self):
        state = self.start("standalone", "A")
        event = self.event(phase="Admission", clusterId="A", action="Join", standalone=True)
        with self.assertRaises(ValueError):
            observe(state, event, 300)
        with tempfile.TemporaryDirectory() as folder:
            record(Path(folder), "machine", lambda _: state)
            with self.assertRaises(ValueError):
                record(Path(folder), "machine", lambda _: dict(state, generation=43, target="B"))

    def test_standalone_upgrade_needs_new_boot_and_desired_version(self):
        state = self.start("standalone", "maintenance")
        event = self.event(
            phase="Maintenance",
            clusterId=None,
            nodeUid=None,
            windowApproved=True,
            os="v2",
            bootId="new",
            healthy=True,
        )
        for bad in [dict(event, bootId="old"), dict(event, os="v1"), dict(event, online=False)]:
            with self.assertRaises(ValueError):
                observe(state, bad, 102)
        self.assertEqual(observe(state, event, 102)["phase"], "Complete")

    def test_machine_history_survives_maintenance_join_move_and_return(self):
        machine = dict(
            machineId="machine",
            nodeName="worker",
            membership="standalone",
            bootId="initial",
            desiredOS="v2",
            online=True,
        )

        def accept(cluster, body):
            return dict(clusterId=cluster, request=body, decision="Accept", preview=True, reason="Ready")

        with tempfile.TemporaryDirectory() as folder:
            directory = Path(folder)
            for generation, target in enumerate(
                ["maintenance", "A", "maintenance", "B", "standalone", "A"], 1
            ):
                now = generation * 10
                machine.update(revision=generation, confirmedAt=now)
                preview = plan(machine, f"op{generation}", generation, target, now, 120, accept)
                start = begin(preview, machine, now)
                if generation == 2:
                    with self.assertRaisesRegex(ValueError, "boot history"):
                        record(directory, "machine", lambda _: dict(start, originalBoot="initial"))
                if generation == 4:
                    with self.assertRaisesRegex(ValueError, "previous membership"):
                        record(directory, "machine", lambda _: dict(start, sourceUid="changed"))
                    with self.assertRaisesRegex(ValueError, "refresh inventory"):
                        record(directory, "machine", lambda _: dict(start, inventoryRevision=3))
                    # Simulate power loss after archiving, before replacing the current record.
                    current = next(p for p in directory.glob("*.json") if p.name.count(".") == 1)
                    os.link(current, current.with_suffix(".3.json"))
                state = record(directory, "machine", lambda _: start)
                cluster, uid = state["source"], state["sourceUid"]
                fields = {
                    "Drain": dict(
                        clusterId=cluster,
                        nodeUid=uid,
                        cordoned=True,
                        drained=True,
                        replacementsReady=True,
                        storageSafe=True,
                    ),
                    "Release": dict(
                        clusterId=cluster,
                        nodeUid=uid,
                        agentStopped=True,
                        credentialsRevoked=True,
                        registrationRemoved=True,
                        routesRemoved=True,
                        volumesDetached=True,
                        dataIsolated=True,
                    ),
                    "Admission": dict(clusterId=target, action="Join", standalone=True),
                    "Enrollment": dict(
                        clusterId=target,
                        nodeUid=f"uid{generation}",
                        role="worker",
                        ready=True,
                        runtimeReady=True,
                        networkReady=True,
                        policyReady=True,
                    ),
                    "Maintenance": dict(
                        clusterId=cluster,
                        nodeUid=uid,
                        windowApproved=True,
                        bootId=f"boot{generation}",
                        os="v2",
                        healthy=True,
                        cordonRestored=True,
                    ),
                }
                for step in range(1, 5):
                    phase = state["phase"]
                    if phase == "Complete":
                        break
                    event = self.event(phase=phase, **fields[phase])
                    event.update(
                        generation=generation, operationId=state["operationId"], confirmedAt=now + step
                    )
                    state = record(directory, "machine", lambda old: observe(old, event, now + step))
                self.assertEqual(state["phase"], "Complete")
                if target == "maintenance":
                    machine["bootId"] = state["history"][-1]["bootId"]
                elif target == "standalone":
                    machine["membership"] = "standalone"
                else:
                    machine["membership"] = dict(clusterId=target, nodeUid=state["history"][-1]["nodeUid"])
            records = [json.loads(p.read_bytes()) for p in directory.glob("*.json")]
            self.assertEqual(sorted(r["generation"] for r in records), list(range(1, 7)))
            self.assertTrue(all(r["phase"] == "Complete" for r in records))
            self.assertEqual(machine["membership"], dict(clusterId="A", nodeUid="uid6"))
