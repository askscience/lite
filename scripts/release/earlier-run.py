#!/usr/bin/env python3
"""The run of publish.yml that already built and tried a commit, for its release.

    scripts/release/earlier-run.py --repo OWNER/NAME --commit SHA [--not RUN]

Prints `run=ID` for $GITHUB_OUTPUT: the newest run by hand on exactly this commit
that succeeded and still has the signed repository of every format (artifacts
site-*); `run=` when there is none, and then the release builds everything itself.
Asks GitHub with `gh`; a question that fails counts as none, said on stderr.
"""

import argparse
import json
import subprocess
import sys

# The jobs of `repo` in .github/workflows/publish.yml.
SITES = {"site-deb", "site-rpm", "site-apk", "site-apk-atom"}


def pick(runs: list, artifacts, commit: str, skip: str) -> str:
    """The id of the run to publish from; `artifacts(id)` lists those of a run."""
    for r in sorted(runs, key=lambda r: r["created_at"], reverse=True):
        if r["head_sha"] != commit or str(r["id"]) == skip or r["event"] != "workflow_dispatch" or r["conclusion"] != "success":
            continue
        if SITES <= {a["name"] for a in artifacts(r["id"]) if not a["expired"]}:
            return str(r["id"])
    return ""


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", required=True)
    ap.add_argument("--commit", required=True)
    ap.add_argument("--not", dest="skip", default="")
    a = ap.parse_args()

    def ask(path: str) -> dict:
        return json.loads(subprocess.run(["gh", "api", f"repos/{a.repo}/actions/{path}"], check=True, stdout=subprocess.PIPE, text=True).stdout)

    try:
        runs = ask(f"workflows/publish.yml/runs?head_sha={a.commit}&per_page=50")["workflow_runs"]
        found = pick(runs, lambda i: ask(f"runs/{i}/artifacts?per_page=100")["artifacts"], a.commit, a.skip)
    except (subprocess.CalledProcessError, KeyError, ValueError) as e:
        print(f"earlier-run: {e}", file=sys.stderr)
        found = ""
    print(f"earlier run of {a.commit[:7]}: {found or 'none, everything is built'}", file=sys.stderr)
    print(f"run={found}")


if __name__ == "__main__":
    main()
