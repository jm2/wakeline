#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests of the workflows' supply-chain rules (as the sibling
projects' are):

- every action is pinned by commit SHA;
- every checkout drops its token (persist-credentials: false);
- every container is pinned by digest; and
- every job has a timeout.

Reads .github/workflows/*.yml, or the directory given as the first argument.
No workflows at all is a pass: there is nothing to check.
"""

from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github" / "workflows"


def workflow_files() -> list[Path]:
    return sorted(WORKFLOWS.glob("*.yml")) + sorted(WORKFLOWS.glob("*.yaml"))


def indent(line: str) -> int:
    return len(line) - len(line.lstrip())


def step_of(lines: list[str], i: int) -> str:
    """The whole step the line at `i` is in: from its `- ` line to the next
    line indented no deeper than that."""
    start = i
    while start > 0 and not lines[start].lstrip().startswith("- "):
        start -= 1
    dash = indent(lines[start])
    end = start + 1
    while end < len(lines) and (not lines[end].strip() or indent(lines[end]) > dash):
        end += 1
    return "\n".join(lines[start:end])


def jobs(text: str) -> dict[str, str]:
    """Each job's text, by id: the keys two spaces in under `jobs:`."""
    out: dict[str, str] = {}
    body = text.split("\njobs:\n", 1)
    if len(body) < 2:
        return out
    current = None
    for line in body[1].splitlines():
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if m:
            current = m.group(1)
            out[current] = ""
        elif line and not line.startswith(" "):
            break
        elif current:
            out[current] += line + "\n"
    return out


class WorkflowRules(unittest.TestCase):
    def test_every_action_is_pinned_by_commit_sha(self) -> None:
        for path in workflow_files():
            for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                m = re.match(r"^\s*(?:-\s+)?uses:\s+(\S+)", line)
                if m and not m.group(1).startswith("./"):
                    self.assertRegex(
                        m.group(1), r"^[\w.-]+/[\w./-]+@[0-9a-f]{40}$", f"{path.name}:{n}"
                    )

    def test_every_checkout_drops_the_token(self) -> None:
        for path in workflow_files():
            lines = path.read_text(encoding="utf-8").splitlines()
            for i, line in enumerate(lines):
                if re.match(r"^\s*(?:-\s+)?uses:\s+actions/checkout@", line):
                    step = step_of(lines, i)
                    self.assertRegex(
                        step, r"\n\s+persist-credentials: false\b", f"{path.name}:{i + 1}:\n{step}"
                    )

    def test_every_container_is_pinned_by_digest(self) -> None:
        for path in workflow_files():
            for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                m = re.match(r"^\s*(?:container|image):\s+(\S+)", line)
                if m:
                    self.assertRegex(m.group(1), r"@sha256:[0-9a-f]{64}$", f"{path.name}:{n}")

    def test_every_job_has_a_timeout(self) -> None:
        for path in workflow_files():
            for job, text in jobs(path.read_text(encoding="utf-8")).items():
                self.assertRegex(text, r"(?m)^    timeout-minutes: \d+", f"{path.name}: {job}")


class Helpers(unittest.TestCase):
    def test_a_step_runs_from_its_dash_to_the_next(self) -> None:
        lines = [
            "    steps:",
            "      - if: x",
            "        uses: actions/checkout@abc",
            "        with:",
            "          persist-credentials: false",
            "      - run: true",
        ]
        self.assertEqual(step_of(lines, 2), "\n".join(lines[1:5]))

    def test_jobs_are_found_by_their_ids(self) -> None:
        text = "on: push\njobs:\n  a:\n    runs-on: x\n  b-c:\n    steps: []\n"
        self.assertEqual(set(jobs(text)), {"a", "b-c"})


if __name__ == "__main__":
    if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
        WORKFLOWS = Path(sys.argv.pop(1))
    unittest.main()
