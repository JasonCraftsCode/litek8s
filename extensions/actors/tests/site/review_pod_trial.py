"""Run only in the isolated guest using the approved synthetic task."""
from hashlib import sha256
import json
from pathlib import Path
import time

TOOLS = ["read_file", "propose_patch", "request_test"]
PRIVATE = Path("/state/private")
HARNESS = "pi@1" if Path("pi-runtime.json").is_file() else "rig@1"


def config(site):
    stock = json.loads(Path("stock.json").read_text())
    return dict(harness=HARNESS, image=site["placement"]["image"], requester="user/ana", owner="user/mira",
                tools=TOOLS, snapshot={"editable": "src/lib.rs", "files": {
                    "src/lib.rs": stock["source"], "Cargo.toml": stock["manifest"]}},
                modelAddress="10.42.0.1:19447")


def launch_review():
    from netcheck import request, approve
    body = dict(requestKey="review-1", actor="agent/support", actorVersion=1, profile="review", tools=TOOLS,
                input="Read src/lib.rs, propose the change to 3 and request a reviewed test.",
                deadline=int(time.time()) + 270)
    row = request("requester", "runs", body, 202)
    assert row["status"] == "pending"
    (PRIVATE / "run").write_text(row["runId"])
    approve(row["runId"])


def read_review():
    from netcheck import request
    result = request("requester", "runs/" + (PRIVATE / "run").read_text())
    (PRIVATE / "review.json").write_text(json.dumps(result))


def trial():
    from threading import Thread
    from waves import build, choice, cost, pids, netcheck, ro, workers, watch, api, ns, v, issue, root, write_result
    from review_model import listener

    actors = pids()
    tested = cost.verify_processes(actors, build)
    issue("model", "review-server", "IP:10.42.0.1")
    patch = {"path": "src/lib.rs", "before": "= 2;", "after": "= 3;"}
    script = [
        {"tool": {"name": "read_file", "arguments": {"path": patch["path"]}}},
        {"tool": {"name": "propose_patch", "arguments": patch}},
        {"tool": {"name": "request_test", "arguments": {"recipe": "rust-test@3"}}},
        {"output": "Ready for review"},
    ]
    images = choice()
    with listener("10.42.0.1", 19447, root / "model.crt", root / "review-server.pem", root / "review-server.key",
                  root / "model-client.pem", script) as fixture:
        thread = Thread(target=fixture.serve_forever, daemon=True)
        thread.start()
        netcheck.run_in("private-client", "launch_review")
        run = (PRIVATE / "run").read_text()
        db = ro()
        observed = []
        jobs_seen = set()
        pods_seen = set()
        signatures = {}
        started = time.monotonic()
        while time.monotonic() - started < 290:
            row = db.execute("SELECT record FROM actor_attempts WHERE run=?", (run,)).fetchone()
            if row is None:
                time.sleep(0.1)
                continue
            attempt = json.loads(row[0])
            pods, jobs = workers()
            assert len(pods) <= 1 and len(jobs) <= 1
            for pod in pods:
                pods_seen.add(pod["metadata"]["uid"])
                assert pod["spec"]["containers"][0]["image"] == images["worker"]
                assert pod["spec"]["automountServiceAccountToken"] is False
            for job in jobs:
                jobs_seen.add(job["metadata"]["uid"])
                assert job["spec"]["template"]["spec"]["containers"][0]["image"] == images["worker"]
            feed = json.loads(api(ns + "/actors-system/configmaps/actors-host-evidence")["data"]["proofs.json"])
            assert set(feed) <= {attempt["attempt"]}
            for key, token in feed.get(attempt["attempt"], {}).items():
                if token not in signatures:
                    signatures[token] = watch.verify(token, key, attempt)
            step = [attempt["phase"], attempt.get("outcome"), fixture.calls]
            if not observed or observed[-1] != step:
                observed.append(step)
                print("progress", step)
            if attempt["phase"] == "cleaned" and not jobs and not pods and not feed:
                break
            time.sleep(0.1)
        else:
            raise TimeoutError("attempt did not drain")
        fixture.shutdown()
        thread.join(2)
        netcheck.run_in("private-client", "read_review")
        state = json.loads((PRIVATE / "review.json").read_text())
        assert len(jobs_seen) == len(pods_seen) == 1 and not thread.is_alive()
        assert attempt["outcome"] == "succeeded" and fixture.calls == 4
        assert state["result"]["output"] == script[-1]["output"] and not state["unresolved"]
        assert state["artifacts"]["patch"] == patch
        assert state["artifacts"]["testRequest"]["status"] == "pending"
        assert len(state["usage"]) == 4 and all(u["chargedMicros"] == 0 for u in state["usage"])
        assert any(x["check"] == "running" and x["workerGuard"] and x["dnsRestricted"]
                   for x in signatures.values())
        assert any(x["check"] == "destroyed" and x["stopped"] and x["workspaceRemoved"]
                   for x in signatures.values())
        assert actors == pids() and tested == cost.verify_processes(actors, build)
        write_result("review", dict(run=run, builds=v, profile=HARNESS, observed=observed,
                                    images={k: images[k] for k in ["worker", "actor", "gateway"]},
                                    jobUid=jobs_seen.pop(), podUid=pods_seen.pop(), signed=list(signatures.values()),
                                    usage=state["usage"], test=state["artifacts"]["testRequest"],
                                    exportSha256=sha256((PRIVATE / "review.json").read_bytes()).hexdigest()))
        print("REVIEW COMPLETE")


if __name__ == "__main__":
    trial()
