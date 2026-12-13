#!/usr/bin/env python3
"""A failed TestFlight upload must not hold back the GitHub release (#84).

Checks the workflows' wiring, then runs the two shell steps that carry the
outcome, exactly as written in the YAML, for each case:

  ios.yml "TestFlight outcome"   success / failure / skipped, release tag or not
  release.yml "Release notes"    the notes say so when the upload failed

Run from the repo root: tools/ci/check-release-gates.py
"""
import os
import subprocess
import sys
import tempfile

import yaml

WF = ".github/workflows"
fails = []


def check(ok, what):
    print(("ok    " if ok else "FAIL  ") + what)
    if not ok:
        fails.append(what)


def load(name):
    with open(os.path.join(WF, name)) as f:
        return yaml.safe_load(f)


def step(job, name):
    found = next((s for s in job["steps"] if s.get("name") == name), None)
    check(found is not None, f"step {name!r} exists")
    return found or {"run": "exit 99"}


def run(script, env, cwd):
    """A step's `run:` under bash -e, as Actions runs it; (code, GITHUB_OUTPUT)."""
    out = os.path.join(cwd, "github_output")
    open(out, "w").close()
    e = dict(os.environ, GITHUB_OUTPUT=out, **env)
    p = subprocess.run(["bash", "-e", "-c", script], env=e, cwd=cwd, capture_output=True, text=True)
    return p.returncode, open(out).read()


ios = load("ios.yml")
rel = load("release.yml")
job = ios["jobs"]["build-and-upload"]
upload = step(job, "Export and upload to TestFlight")
outcome = step(job, "TestFlight outcome")

# ── wiring ──────────────────────────────────────────────────────────────────
check(upload.get("continue-on-error") is True, "the TestFlight upload may fail without failing the job")
others = [s.get("name") for s in job["steps"] if s.get("continue-on-error") and s is not upload]
check(not others, f"no other iOS step may fail quietly (the build must stay red): {others}")
check(upload.get("id") == "upload" and "steps.upload.outcome" in str(outcome.get("env")),
      "the outcome step reads the upload's outcome")
check(outcome.get("if") == "always()", "the outcome step runs after a failed upload")
check("steps.testflight.outputs.testflight" in str(job.get("outputs")), "the job outputs `testflight`")
# PyYAML reads the bare key `on` as True.
call = (ios.get("on") or ios.get(True))["workflow_call"]
check("jobs.build-and-upload.outputs.testflight" in str(call.get("outputs")), "workflow_call passes `testflight` out")
rjob = rel["jobs"]["release"]
check("ios" in rjob["needs"], "the release still waits for the iOS build")
notes = step(rjob, "Release notes")
check("needs.ios.outputs.testflight" in str(notes.get("env")), "the release notes read the upload's outcome")

# ── the outcome step, run ───────────────────────────────────────────────────
with tempfile.TemporaryDirectory() as d:
    for oc, tag, code, val, what in [
        ("success", "true", 0, "uploaded", "uploaded"),
        ("failure", "true", 0, "failed", "upload failed on a release tag: job green, release goes ahead"),
        ("failure", "false", 1, "failed", "upload failed on an ios-v* tag: job red"),
        ("skipped", "false", 0, "skipped", "no upload asked for"),
    ]:
        c, out = run(outcome["run"], {"OUTCOME": oc, "RELEASE_TAG": tag}, d)
        check(c == code and f"testflight={val}" in out, f"outcome {oc}/release={tag}: {what} (exit {c}, {out.strip()!r})")

# ── the release notes, run ──────────────────────────────────────────────────
for tf, says in [("failed", True), ("uploaded", False), ("", False)]:
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(os.path.join(d, "dist"))
        open(os.path.join(d, "dist", "OpenDeck-DJ-9.9.9-1.ipa"), "w").close()
        c, _ = run(notes["run"], {"TESTFLIGHT": tf, "VERSION": "9.9.9", "REPO": "o/r", "TAG": "v9.9.9"}, d)
        nf = os.path.join(d, "dist", "release-notes.md")
        text = open(nf).read() if os.path.exists(nf) else ""
        check(c == 0 and ("did not reach TestFlight" in text) == says,
              f"release notes with testflight={tf or 'unset'}: {'say' if says else 'do not say'} the upload failed")

print(f"\n{'all ok' if not fails else f'{len(fails)} failed'}")
sys.exit(1 if fails else 0)
