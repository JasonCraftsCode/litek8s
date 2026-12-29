#!/usr/bin/env python3
"""Pair the disposable Git connector with one measured, offline KVM build."""
import argparse
import json
import os
import platform
import re
import select
import subprocess
import tempfile
import time
from pathlib import Path

import audit
import stage
import trial
from stage import canonical, digest, require, sha

DOMAIN = "litek8s.actors/repository-release/v1"


def validate(challenge, approved, now, review_pin=None):
    _, inputs = stage.fixture("pass")
    item = challenge["candidate"]
    fields = {"candidate", "candidateId", "approved", "fixture", "generation",
              "recipient", "issuedAt", "reviewExpiresAt"}
    if review_pin is not None:
        fields.add("reviewSha256")
        require(re.fullmatch("[0-9a-f]{64}", review_pin) and challenge["reviewSha256"] == review_pin,
                "wrong connected review")
    require(set(challenge) == fields
            and challenge["approved"] == approved and challenge["fixture"] == sha(canonical(inputs))
            and challenge["generation"] == 4 and challenge["recipient"] == "user/disposable"
            and challenge["reviewExpiresAt"] == challenge["issuedAt"] + 180
            and challenge["issuedAt"] <= now < challenge["reviewExpiresAt"] - 90,
            "wrong release or stale review")
    require(set(item) == {"repository", "base", "head", "grant", "patch", "offset",
                          "original_sha256", "proposed_sha256"}
            and challenge["candidateId"] == sha(canonical(item))
            and re.fullmatch("[0-9a-f]{32}", item["repository"]) and re.fullmatch("[0-9a-f]{64}", item["grant"])
            and all(re.fullmatch("[0-9a-f]{40}", item[k]) for k in ("base", "head"))
            and item["base"] != item["head"] and item["original_sha256"] == inputs["source"]
            and item["proposed_sha256"] == inputs["reviewed"]
            and item["patch"] == {"path": "src/lib.rs", "before": "= 2;", "after": "= 3;"}
            and item["offset"] == stage.SOURCE.index(b"= 2;"), "wrong Git candidate")


def bind(challenge, permission, run, runtime, source, host):
    """Issue a repository-specific report only after verifying the original."""
    source.verify(DOMAIN, permission)
    source.verify(trial.SOURCE_DOMAIN, run["source"])
    host.verify(trial.REPORT_DOMAIN, run["report"])
    host.verify(trial.OBSERVATION_DOMAIN, run["observation"])
    observed = run["observation"]["payload"]
    report = run["report"]["payload"]
    job = run["assignment"]
    require(permission["payload"] == {"challenge": sha(canonical(challenge)), "fixture": challenge["fixture"]}
            and job["candidate"] == challenge["fixture"] == sha(canonical(run["source"]["payload"]))
            and job["runtimeQualification"] == sha(canonical(runtime))
            and job["inventory"] == runtime["inventory"] and job["limits"] == trial.LIMITS
            and job["recipient"] == challenge["recipient"] and job["generation"] == 1
            and challenge["issuedAt"] <= job["issuedAt"] <= report["startedAt"] <= report["destroyedAt"]
            and report["destroyedAt"] <= int(time.time()) < job["expiresAt"] <= challenge["reviewExpiresAt"]
            and report["assignment"] == sha(canonical([trial.REPORT_DOMAIN, stage.RECIPE, job]))
            and report["boot"] == job["boot"] and report["exitCode"] == 0 and report["destroyed"] is True
            and report["cancelled"] is False and observed["report"] == sha(canonical(report))
            and observed["authorized"] is True and observed["outcome"] == "passed" and observed["vmExit"] == 0,
            "unverified machine result")
    bound = {**job, "candidate": challenge["candidateId"], "generation": challenge["generation"],
             "runtimeQualification": challenge["approved"]}
    claim = {**report, "assignment": sha(canonical([trial.REPORT_DOMAIN, stage.RECIPE, bound]))}
    return {"permission": permission, "machineReport": run["report"], "runtime": job["runtimeQualification"],
            "attempt": job["attempt"], "issuedAt": job["issuedAt"], "image": job["image"], "boot": job["boot"],
            "inventory": job["inventory"], "report": host.sign(trial.REPORT_DOMAIN, claim)}


def receive(pipe):
    deadline = time.monotonic() + 20
    frame = bytearray()
    while not frame.endswith(b"\n"):
        left = deadline - time.monotonic()
        require(left > 0 and select.select([pipe], [], [], left)[0], "no repository challenge")
        part = os.read(pipe.fileno(), 4096)
        require(part and len(frame) + len(part) <= 8192, "empty or oversize challenge")
        frame.extend(part)
    return json.loads(frame, object_pairs_hook=audit.unique)


def pair(work, actors, git, openssl, manifest, approved, execute, review=None):
    require(sha(canonical(manifest)) == approved and digest(actors) == manifest["actors"]
            and digest(git) == manifest["git"] and digest(openssl) == manifest["openssl"],
            "unapproved supervisor or connector")
    source = trial.Issuer(work, openssl, "source")
    host = trial.Issuer(work, openssl, "host")
    command = [actors, "repository-kvm-trial", "--git", git, "--git-sha256", manifest["git"],
               "--approved", approved, "--source-key", source.public, "--supervisor-key", host.public]
    review_pin = manifest.get("reviewSha256")
    require((review_pin is None) == (review is None), "missing or unexpected review export")
    if review is not None:
        require(review.is_file() and review.stat().st_size <= 65536 and digest(review) == review_pin,
                "review export changed")
        command += ["--review", review.resolve(strict=True), "--review-sha256", review_pin]
    with tempfile.TemporaryDirectory(prefix="actors-bridge-") as directory:
        child = subprocess.Popen(command, cwd=directory, env={"TMPDIR": directory, "HOME": directory, "LC_ALL": "C"},
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, close_fds=True)
        try:
            challenge = receive(child.stdout)
            validate(challenge, approved, int(time.time()), review_pin)
            permission = source.sign(DOMAIN, {"challenge": sha(canonical(challenge)), "fixture": challenge["fixture"]})
            run = execute(source, host)
            reply = bind(challenge, permission, run, manifest["recipe"], source, host)
            frame = canonical(reply)
            require(len(frame) <= 16384, "oversize machine reply")
            output, _ = child.communicate(input=frame, timeout=30)
            require(child.returncode == 0 and len(output) <= 65536, "connector refused publication trial")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)
            child.stdout.close()
            child.stdin.close()
    result = json.loads(output, object_pairs_hook=audit.unique)
    require(result["livePublication"] is False and result["siteQualified"] is False
            and result["projectCodeExecuted"] is False and result["syntheticRecipeExecuted"] is True
            and result["challenge"] == challenge and result["evidence"] == reply
            and result["publication"]["pullRequests"] == 1 and len(result["publication"]["events"]) == 2,
            "unexpected publication result")
    return {"sourceKey": source.public, "supervisorKey": host.public, "machine": run, "repository": result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("kernel", "sysroot", "actors", "git"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--kernel-sha256", default=trial.KERNEL_PIN)
    parser.add_argument("--qemu", type=Path, default=Path("/usr/bin/qemu-system-x86_64"))
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    parser.add_argument("--approved")
    parser.add_argument("--review", type=Path)
    args = parser.parse_args()
    require(platform.system() == "Linux" and platform.machine() == "x86_64" and os.geteuid() != 0
            and os.access("/dev/kvm", os.R_OK | os.W_OK), "requires unprivileged x86_64 KVM")
    require(digest(args.kernel) == args.kernel_sha256, "wrong kernel")
    qemu, git, actors, openssl = [p.resolve(strict=True) for p in (args.qemu, args.git, args.actors, args.openssl)]
    with tempfile.TemporaryDirectory(prefix="actors-paired-", dir="/tmp") as tmp:
        work = Path(tmp)
        runtime = stage.prepare(work, args.kernel, qemu, args.sysroot)
        require(runtime["kernel"] == args.kernel_sha256, "kernel changed")
        manifest = {"actors": digest(actors), "git": digest(git), "openssl": digest(openssl),
                    "supervisor": digest(Path(__file__)), "recipe": runtime}
        if args.review is not None:
            require(args.review.is_file() and args.review.stat().st_size <= 65536, "invalid review export")
            manifest["reviewSha256"] = digest(args.review)
        pin = sha(canonical(manifest))
        result = {"manifest": manifest, "sha256": pin, "siteQualified": False, "executed": False}
        if args.approved:
            require(args.approved == pin, "unreviewed paired trial")

            def execute(source, host):
                return trial.exercise(work, qemu, runtime, "pass", set(), source, host)

            result.update(executed=True, **pair(work, actors, git, openssl, manifest, pin, execute, args.review))
    print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
