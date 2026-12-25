#!/usr/bin/env python3
"""Takes the archives a rehearsal has just built, when they are what this commit would build.

    scripts/release/reuse-build.py ARTIFACT OUTDIR PACKAGE...

For publish-one.yml, with `gh` signed in. A rehearsal (branch rehearse/...) and the
publication after it compile the same programs: this looks for the newest rehearsal
of an ancestor commit from which only files that reach no archive differ (HARMLESS),
and unpacks its ARTIFACT into OUTDIR. Every PACKAGE must be there in the version the
source has. Exits 1 when there is none: the caller then builds.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import importlib

version_of = importlib.import_module("one-app").version_of
REPO = os.environ["GITHUB_REPOSITORY"]
SHA = os.environ["GITHUB_SHA"]
# What runs after the archives are made. Everything else may end up in one.
HARMLESS = (".github/", "docs/", "scripts/release/smoke-test.sh", "scripts/release/build-repo.sh",
            "scripts/release/nfpm-configs.py", "scripts/release/one-app.py", "scripts/release/reuse-build.py")


def api(path):
    return json.loads(subprocess.run(["gh", "api", f"repos/{REPO}/{path}"], check=True, stdout=subprocess.PIPE, text=True).stdout)


def same_programs(old):
    if old == SHA:
        return True
    diff = api(f"compare/{old}...{SHA}")
    files = diff.get("files", [])
    # GitHub lists 300 files at most: more than that is no small difference.
    return diff["status"] == "ahead" and len(files) < 300 and all(f["filename"].startswith(HARMLESS) for f in files)


def main():
    artifact, out, packages = sys.argv[1], Path(sys.argv[2]), sys.argv[3:]
    for run in api("actions/workflows/publish-one.yml/runs?event=push&per_page=30")["workflow_runs"]:
        if not run["head_branch"].startswith("rehearse/") or run["head_repository"]["full_name"] != REPO:
            continue
        if not any(a["name"] == artifact and not a["expired"] for a in api(f"actions/runs/{run['id']}/artifacts?per_page=50")["artifacts"]):
            continue
        if not same_programs(run["head_sha"]):
            continue
        subprocess.run(["gh", "run", "download", str(run["id"]), "-R", REPO, "-n", artifact, "-D", str(out)], check=True)
        have = {f.name for f in out.iterdir()}
        missing = [p for p in packages if not any(n.startswith(f"{p}-{version_of(p)[1]}-") for n in have)]
        if missing:
            print(f"run {run['id']} lacks {' '.join(missing)}")
            for f in out.iterdir():
                f.unlink()
            continue
        print(f"the archives of rehearsal {run['id']} ({run['head_sha'][:7]}): nothing compiled again")
        return
    sys.exit("no rehearsal with the same programs: building")


if __name__ == "__main__":
    main()
