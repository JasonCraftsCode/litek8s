"""Run only in the isolated guest using the approved synthetic task."""
import json
import time
from hashlib import sha256
from pathlib import Path

TOOLS = ["read_file", "propose_patch", "request_test"]
PRIVATE = Path("/state/private")
REPOSITORY = {
    "id": "example/stock", "base": "fcf76b04b589ef68a1c7da90818fbea99933a599",
    "snapshotDigest": "sha256:9cf119f62ff023485affa951a37e6f40e31329a7c28d48f54f7da91b775fae79",
}
HARNESS = "pi@1" if Path("pi-runtime.json").is_file() else "rig@1"


GOOSE = Path("goose-managed").is_file()
SKILLS = {"stock-check": "Check the approved stock constant before requesting the test.",
          "other-review": "This text is outside the selected skill set."}
if GOOSE:
    HARNESS = "goose-managed@1"
    TOOLS.append("load_skill")

REFERENCE = Path("review-reference.txt")
READS = ["src/lib.rs"] + (["Cargo.toml", "docs/reference.txt"] if REFERENCE.is_file() else [])


def config(site):
    stock = json.loads(Path("stock.json").read_text())
    files = {"src/lib.rs": stock["source"], "Cargo.toml": stock["manifest"]}
    if REFERENCE.is_file():
        files["docs/reference.txt"] = REFERENCE.read_text()
    snapshot = {"editable": "src/lib.rs", "files": files}
    if GOOSE:
        snapshot["skills"] = SKILLS
    return {"harness": HARNESS, "image": site["placement"]["image"], "requester": "user/ana", "owner": "user/mira",
            "tools": TOOLS, "snapshot": snapshot,
            "repository": REPOSITORY, "modelAddress": "10.42.0.1:19447"}


def launch_review():
    from netcheck import approve, request, tool
    body = {"requestKey": "review-1", "actor": "agent/support", "actorVersion": 1, "profile": "review", "tools": TOOLS,
            "input": f"Read {', '.join(READS)}, propose the change to 3 and request a reviewed test.",
            "deadline": int(time.time()) + 270, "optionalTools": ["shell"]}
    if GOOSE:
        body["skills"] = ["stock-check"]
        body["input"] = "Load stock-check. " + body["input"]
    preview = request("requester", "access/preview", body)
    assert preview["dispatch"] is False and preview["intent"]["repository"] == REPOSITORY
    assert preview["intent"]["omitted"] == ["shell"] and preview["intent"]["harness"] == HARNESS
    if GOOSE:
        skill_pin = sha256(json.dumps(SKILLS["stock-check"]).encode()).hexdigest()
        assert preview["intent"]["skills"] == {"stock-check": "sha256:" + skill_pin}
        assert "other-review" not in json.dumps(preview)
        assert preview["intent"]["catalog"]["tools"][-1]["inputSchema"]["properties"]["name"]["enum"] == body["skills"]
    assert tool("access_preview", body) == preview
    assert request("reviewer", "requests")["items"] == []
    row = request("requester", "runs", body, 202)
    assert row["status"] == "pending" and row["digest"] == preview["digest"]
    assert request("requester", "runs", body) == row
    pending, = request("reviewer", "requests")["items"]
    assert pending["requestId"] == row["runId"] and pending["digest"] == row["digest"]
    assert "intent" not in pending and "input" not in pending
    (PRIVATE / "run").write_text(row["runId"])
    approve(row["runId"])
    assert request("reviewer", "requests")["items"] == []


def read_review():
    from netcheck import request
    result = request("requester", "runs/" + (PRIVATE / "run").read_text())
    (PRIVATE / "review.json").write_text(json.dumps(result))


def trial():
    from threading import Thread

    from review_model import listener
    from review_pod_observer import observe, report
    from waves import (
        api,
        build,
        choice,
        cost,
        issue,
        netcheck,
        ns,
        pids,
        ro,
        root,
        v,
        watch,
        workers,
        write_result,
    )

    actors = pids()
    tested = cost.verify_processes(actors, build)
    issue("model", "review-server", "IP:10.42.0.1")
    patch = {"path": "src/lib.rs", "before": "= 2;", "after": "= 3;"}
    script = [
        *({"tool": {"name": "read_file", "arguments": {"path": path}}} for path in READS),
        {"tool": {"name": "propose_patch", "arguments": patch}},
        {"tool": {"name": "request_test", "arguments": {"recipe": "rust-test@3"}}},
        {"output": "Ready for review"},
    ]
    if GOOSE:
        script.insert(0, {"tool": {"name": "load_skill", "arguments": {"name": "stock-check"}},
                          "expectedText": SKILLS["stock-check"]})
    images = choice()
    with listener("10.42.0.1", 19447, root / "model.crt", root / "review-server.pem", root / "review-server.key",
                  root / "model-client.pem", script) as fixture:
        thread = Thread(target=fixture.serve_forever, daemon=True)
        thread.start()
        with observe() as rows:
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
        assert attempt["outcome"] == "succeeded" and fixture.calls == len(script)
        assert state["result"]["output"] == script[-1]["output"] and not state["unresolved"]
        assert state["reviewers"] == ["user/lee"]
        assert state["intent"]["repository"] == REPOSITORY
        if GOOSE:
            assert state["artifacts"]["snapshot"]["skills"] == {"stock-check": SKILLS["stock-check"]}
        assert state["artifacts"]["patch"] == patch
        assert state["artifacts"]["testRequest"]["status"] == "pending"
        assert len(state["usage"]) == len(script) and all(u["chargedMicros"] == 0 for u in state["usage"])
        assert any(x["check"] == "running" and x["workerGuard"] and x["dnsRestricted"]
                   for x in signatures.values())
        assert any(x["check"] == "management" and x["checkedDenials"] and x["cleanupAuthorized"]
                   and x["jobOutcome"] == "succeeded" and x["poduid"] in pods_seen for x in signatures.values())
        assert any(x["check"] == "destroyed" and x["stopped"] and x["workspaceRemoved"]
                   for x in signatures.values())
        assert actors == pids() and tested == cost.verify_processes(actors, build)
        pod_uid = pods_seen.pop()
        write_result("review", dict(run=run, builds=v, profile=HARNESS, observed=observed,
                                    **report(rows, pod_uid),
                                    images={k: images[k] for k in ["worker", "actor", "gateway"]},
                                    jobUid=jobs_seen.pop(), podUid=pod_uid, signed=list(signatures.values()),
                                    **({"skills": state["intent"]["skills"]} if GOOSE else {}),
                                    reads=READS, usage=state["usage"], test=state["artifacts"]["testRequest"],
                                    repository=REPOSITORY, previewDigest=state["digest"],
                                    omitted=state["intent"]["omitted"], independentVotes=state["independentVotes"],
                                    exportSha256=sha256((PRIVATE / "review.json").read_bytes()).hexdigest()))
        print("REVIEW COMPLETE")


if __name__ == "__main__":
    trial()
