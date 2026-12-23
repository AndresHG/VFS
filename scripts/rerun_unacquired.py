#!/usr/bin/env python3
"""Runs again the CI jobs that GitHub cancelled because no machine took them.

    python3 scripts/rerun_unacquired.py <run id> [--dry-run]

GitHub cancels a job that waits too long for a hosted runner, as it does with macOS ones when it
is short of Macs. That says nothing about the code, so .github/workflows/rerun-unacquired.yml
calls this when a `ci` run ends. A run is started again only when every job that did not pass
was cancelled that way: a failed test, a person's cancel or a newer push is left as it is. The
job's annotation tells them apart; the job itself looks the same in all three. At most
MAX_ATTEMPTS attempts in total. Needs `gh` and GITHUB_REPOSITORY.
"""

import json
import os
import subprocess
import sys

MAX_ATTEMPTS = 3
NOT_ACQUIRED = "was not acquired by Runner"


def decide(run, jobs, messages, newest_id):
    """(run it again?, why). `messages`: the annotations of each job that did not pass, by job id."""
    missed = [j for j in jobs if j["conclusion"] not in ("success", "skipped")]
    if not missed:
        return False, "every job passed"
    for job in missed:
        if job["conclusion"] != "cancelled" or not any(NOT_ACQUIRED in m for m in messages[job["id"]]):
            return False, f"{job['name']} ended as {job['conclusion']}, not for want of a machine"
    if (run["head_repository"] or {}).get("full_name") != run["repository"]["full_name"]:
        return False, "the run is from a fork"
    # A re-run of an old run would cancel the newer one: they share ci.yml's concurrency group.
    if newest_id != run["id"]:
        return False, f"run {newest_id} is newer on {run['head_branch']}"
    if run["run_attempt"] >= MAX_ATTEMPTS:
        return False, f"no machine in {run['run_attempt']} attempts; start it by hand"
    return True, f"no machine took {', '.join(j['name'] for j in missed)} (attempt {run['run_attempt']})"


def gh(*args):
    return subprocess.run(["gh", "api", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def main(argv):
    run_id = int(argv[0])
    repo = f"repos/{os.environ['GITHUB_REPOSITORY']}"
    run = json.loads(gh(f"{repo}/actions/runs/{run_id}"))
    jobs = json.loads(gh(f"{repo}/actions/runs/{run_id}/attempts/{run['run_attempt']}/jobs"))["jobs"]
    messages = {
        j["id"]: [a["message"] for a in json.loads(gh(f"{repo}/check-runs/{j['id']}/annotations"))]
        for j in jobs
        if j["conclusion"] not in ("success", "skipped")
    }
    newest = json.loads(gh("--method", "GET", f"{repo}/actions/workflows/{run['workflow_id']}/runs",
                           "-f", f"branch={run['head_branch']}", "-f", "per_page=1"))
    again, why = decide(run, jobs, messages, newest["workflow_runs"][0]["id"])
    print(f"{'Running again' if again else 'Left as it is'}: {why}")
    if again and "--dry-run" not in argv:
        gh("--method", "POST", f"{repo}/actions/runs/{run_id}/rerun-failed-jobs")


if __name__ == "__main__":
    main(sys.argv[1:])
