#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests of the workflows' supply-chain rules (as the sibling
projects' are):

- every action is pinned by commit SHA;
- every checkout drops its token (persist-credentials: false);
- every container is pinned by digest (scripts/container-pins.py, whose
  --check and --update are tested here too, along with sync-report-issue.sh);
- every job has a timeout.

Reads .github/workflows/*.yml, or the directory given as the first argument.
No workflows at all is a pass: there is nothing to check.
"""

from __future__ import annotations

import contextlib
import datetime
import importlib.util
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True  # no scripts/__pycache__ left behind

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github" / "workflows"

_spec = importlib.util.spec_from_file_location(
    "container_pins", Path(__file__).resolve().parent / "container-pins.py"
)
assert _spec is not None and _spec.loader is not None
cp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cp)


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
        files = workflow_files()
        if not files:
            return
        pins = cp.read_pins(files)
        cp.grouped(pins)

    def test_every_job_has_a_timeout(self) -> None:
        for path in workflow_files():
            for job, text in jobs(path.read_text(encoding="utf-8")).items():
                self.assertRegex(text, r"(?m)^    timeout-minutes: \d+", f"{path.name}: {job}")


class ContainerPinsTest(unittest.TestCase):
    D1, D2 = "1" * 64, "2" * 64

    def setUp(self) -> None:
        self.dir = Path(tempfile.mkdtemp(prefix="workflow-pins-test."))
        self.addCleanup(shutil.rmtree, self.dir)
        (self.dir / "a.yml").write_text(
            "jobs:\n  x:\n    container: debian:trixie@sha256:" + self.D1 + " # trixie, 2026-01-01\n"
            "  y:\n    container:\n      image: ghcr.io/o/i:t-1@sha256:" + self.D1 + " # t-1, 2026-01-05\n"
            "      options: --privileged\n",
            encoding="utf-8",
        )
        (self.dir / "b.yml").write_text(
            "jobs:\n  z:\n    container: debian:trixie@sha256:" + self.D1 + " # trixie, 2026-01-03\n",
            encoding="utf-8",
        )
        patcher = mock.patch.object(cp, "WORKFLOWS", self.dir)
        patcher.start()
        self.addCleanup(patcher.stop)

    def run_main(self, mode: str, now: dict, today: datetime.date):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(cp, "current_digest", lambda n, t: now[(n, t)]), \
                mock.patch.object(cp.datetime, "date", wraps=datetime.date) as date, \
                mock.patch.object(sys, "argv", ["container-pins.py", mode]), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            date.today.return_value = today
            status = cp.main()
        return status, out.getvalue(), err.getvalue()

    def test_reads_inline_and_mapping_pins(self) -> None:
        names = sorted((m.group("name"), m.group("tag")) for _, _, m in cp.read_pins())
        self.assertEqual(names, [("debian", "trixie"), ("debian", "trixie"), ("ghcr.io/o/i", "t-1")])

    def test_unpinned_image_is_refused(self) -> None:
        (self.dir / "c.yml").write_text("jobs:\n  x:\n    container: fedora:latest\n", encoding="utf-8")
        with self.assertRaises(cp.PinError):
            cp.read_pins()

    def test_comment_must_name_the_tag(self) -> None:
        (self.dir / "c.yml").write_text(
            "jobs:\n  x:\n    container: fedora:45@sha256:" + self.D1 + " # 44, 2026-01-01\n",
            encoding="utf-8",
        )
        with self.assertRaises(cp.PinError):
            cp.read_pins()

    def test_one_tag_pinned_to_two_digests_is_refused(self) -> None:
        (self.dir / "c.yml").write_text(
            "jobs:\n  x:\n    container: debian:trixie@sha256:" + self.D2 + " # trixie, 2026-01-01\n",
            encoding="utf-8",
        )
        with self.assertRaises(cp.PinError):
            cp.grouped(cp.read_pins())

    def test_no_change(self) -> None:
        now = {("debian", "trixie"): "sha256:" + self.D1, ("ghcr.io/o/i", "t-1"): "sha256:" + self.D1}
        status, out, _ = self.run_main("--check", now, datetime.date(2026, 2, 1))
        self.assertEqual(status, 0)
        self.assertIn("No pinned container tag has moved", out)

    def test_a_moved_tag_is_reported_once_the_pin_is_old_enough(self) -> None:
        now = {("debian", "trixie"): "sha256:" + self.D2, ("ghcr.io/o/i", "t-1"): "sha256:" + self.D1}
        pinned = datetime.date(2026, 1, 1)  # the older of debian:trixie's two pin dates
        old_enough = pinned + datetime.timedelta(days=cp.MIN_AGE_DAYS)
        status, out, _ = self.run_main("--check", now, old_enough)
        self.assertEqual(status, 3)
        self.assertIn("| `debian:trixie` | `sha256:111111111111…` | 2026-01-01 |", out)
        self.assertIn("sha256:" + self.D2, out)
        status, out, _ = self.run_main("--check", now, old_enough - datetime.timedelta(days=1))
        self.assertEqual(status, 0)
        self.assertIn("`debian:trixie`", out)

    def test_update_repins_every_reference_of_a_moved_tag(self) -> None:
        now = {("debian", "trixie"): "sha256:" + self.D2, ("ghcr.io/o/i", "t-1"): "sha256:" + self.D1}
        status, out, _ = self.run_main("--update", now, datetime.date(2026, 2, 1))
        self.assertEqual(status, 0)
        self.assertIn("re-pinned 2", out)
        a = (self.dir / "a.yml").read_text(encoding="utf-8")
        self.assertIn("container: debian:trixie@sha256:" + self.D2 + " # trixie, 2026-02-01\n", a)
        self.assertIn("image: ghcr.io/o/i:t-1@sha256:" + self.D1 + " # t-1, 2026-01-05\n", a)
        self.assertIn("      options: --privileged\n", a)
        self.assertIn(self.D2, (self.dir / "b.yml").read_text(encoding="utf-8"))

    def test_the_issue_is_commented_on_when_a_tag_moves_again(self) -> None:
        fake = self.dir / "bin"
        fake.mkdir()
        (fake / "gh").write_text(
            "#!/bin/bash\n"
            'echo "$1 $2" >> "$FAKE_DIR/log"\n'
            'case "$1 $2" in\n'
            '  "issue list") cat "$FAKE_DIR/number" ;;\n'
            '  "issue view") cat "$FAKE_DIR/body" ;;\n'
            '  "issue create"|"issue edit") cp "${@: -1}" "$FAKE_DIR/body" ;;\n'
            "esac\n",
            encoding="utf-8",
        )
        (fake / "gh").chmod(0o755)
        (self.dir / "number").write_text("", encoding="utf-8")
        (self.dir / "intro.md").write_text("Intro.\n", encoding="utf-8")
        env = {
            **os.environ,
            "PATH": f"{fake}:{os.environ['PATH']}",
            "FAKE_DIR": str(self.dir),
            "TMPDIR": str(self.dir),
            "REPOSITORY": "o/r",
            "GITHUB_RUN_ID": "1",
        }
        env.pop("RUNNER_TEMP", None)
        script = Path(__file__).resolve().parent / "sync-report-issue.sh"
        trixie = ("debian", "trixie")
        old_enough = datetime.date(2026, 1, 1) + datetime.timedelta(days=cp.MIN_AGE_DAYS)

        def sync(current: str) -> list[str]:
            now = {trixie: "sha256:" + current, ("ghcr.io/o/i", "t-1"): "sha256:" + self.D1}
            status, out, _ = self.run_main("--check", now, old_enough)
            (self.dir / "report.md").write_text(out, encoding="utf-8")
            (self.dir / "log").write_text("", encoding="utf-8")
            subprocess.run(
                ["bash", str(script), "T", str(status), str(self.dir / "report.md"), str(self.dir / "intro.md")],
                env=env,
                check=True,
            )
            return (self.dir / "log").read_text(encoding="utf-8").split("\n")[:-1]

        self.assertEqual(sync(self.D2), ["issue list", "issue create"])
        (self.dir / "number").write_text("7\n", encoding="utf-8")
        self.assertEqual(sync(self.D2), ["issue list", "issue view", "issue edit"])
        self.assertEqual(sync("3" * 64), ["issue list", "issue view", "issue comment", "issue edit"])
        self.assertEqual(sync("3" * 64), ["issue list", "issue view", "issue edit"])
        self.assertEqual(sync(self.D1), ["issue list", "issue close"])

    def test_registry_names(self) -> None:
        self.assertEqual(cp.split_name("debian"), ("registry-1.docker.io", "library/debian"))
        self.assertEqual(cp.split_name("o/i"), ("registry-1.docker.io", "o/i"))
        self.assertEqual(
            cp.split_name("registry.fedoraproject.org/fedora"),
            ("registry.fedoraproject.org", "fedora"),
        )
        self.assertEqual(
            cp.split_name("ghcr.io/flathub-infra/flatpak-github-actions"),
            ("ghcr.io", "flathub-infra/flatpak-github-actions"),
        )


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
