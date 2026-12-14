"""dmctl --wait: blocking for the Mate's lease instead of refusing (no hardware).

uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl_lockwait.py'
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_dmctl import ROOT, dmctl

DMCTL = ROOT / "tools" / "dmctl.py"
SERIAL = "0A1B2C3D4E5F"


class FakeTime:
    """A clock that only the sleeps move."""

    def __init__(self) -> None:
        self.now = 100.0
        self.slept: list[float] = []

    def clock(self) -> float:
        return self.now

    def sleep(self, s: float) -> None:
        self.slept.append(s)
        self.now += s


def held(path: Path, who: str = "agent A", pid: int | None = None) -> str:
    return dmctl.lock_take(path, who, 30, None, pid)


class WaitingTest(unittest.TestCase):
    def setUp(self) -> None:
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        p = unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d.name})
        p.start()
        self.addCleanup(p.stop)
        self.path = dmctl.lock_path(SERIAL)

    def attempt(self) -> str:
        return dmctl.lock_take(self.path, "agent B", 30)

    def test_free_does_not_wait(self) -> None:
        t = FakeTime()
        dmctl.lock_waiting(self.path, self.attempt, 60, t.sleep, t.clock)
        self.assertEqual(t.slept, [])

    def test_waits_until_released_and_says_who(self) -> None:
        tok = held(self.path)
        t = FakeTime()
        calls = 0

        def sleep(s: float) -> None:
            nonlocal calls
            t.sleep(s)
            calls += 1
            if calls == 5:
                dmctl.lock_release(self.path, tok)

        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            dmctl.lock_waiting(self.path, self.attempt, 60, sleep, t.clock)
        self.assertEqual(len(t.slept), 5)
        self.assertEqual(dmctl.lock_state(self.path)["who"], "agent B")
        lines = err.getvalue().splitlines()
        self.assertEqual(len(lines), 1, "one line while the holder stays")
        self.assertIn("agent A", lines[0])
        self.assertIn("since", lines[0])

    def test_reminds_every_minute_and_on_a_new_holder(self) -> None:
        held(self.path)
        t = FakeTime()
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(dmctl.LockHeld):
            dmctl.lock_waiting(self.path, self.attempt, 150, t.sleep, t.clock)
        self.assertEqual(len(err.getvalue().splitlines()), 3, "at 0, 60 and 120 s")
        self.assertAlmostEqual(t.now - 100.0, 150, delta=0.01)

    def test_timeout_raises_the_holder(self) -> None:
        held(self.path)
        t = FakeTime()
        with (
            contextlib.redirect_stderr(io.StringIO()),
            self.assertRaises(dmctl.LockHeld) as cm,
        ):
            dmctl.lock_waiting(self.path, self.attempt, 3, t.sleep, t.clock)
        self.assertEqual(cm.exception.args[0]["who"], "agent A")
        self.assertLessEqual(t.now - 100.0, 3.01, "no sleeping past the limit")

    def test_zero_is_the_old_refusal(self) -> None:
        held(self.path)
        t = FakeTime()
        with self.assertRaises(dmctl.LockHeld):
            dmctl.lock_waiting(self.path, self.attempt, 0, t.sleep, t.clock)
        self.assertEqual(t.slept, [])

    def test_stale_lease_is_taken_at_once(self) -> None:
        """A holder whose process is gone, or whose lease ran out, does not make anyone wait."""
        gone = subprocess.Popen([sys.executable, "-c", "pass"])
        gone.wait()
        held(self.path, "dead process", gone.pid)
        t = FakeTime()
        dmctl.lock_waiting(self.path, self.attempt, 60, t.sleep, t.clock)
        self.assertEqual(t.slept, [])
        self.assertEqual(dmctl.lock_state(self.path)["who"], "agent B")
        dmctl.lock_release(self.path, None, force=True)
        dmctl.lock_take(self.path, "expired", 0.001)
        time.sleep(0.1)
        dmctl.lock_waiting(self.path, self.attempt, 60, t.sleep, t.clock)
        self.assertEqual(t.slept, [])

    def test_wait_settings(self) -> None:
        ns = dmctl.argparse.Namespace
        with unittest.mock.patch.dict(os.environ, {"DMCTL_LOCK_WAIT": ""}):
            self.assertEqual(dmctl.lock_wait_seconds(ns()), 0)
            self.assertEqual(dmctl.lock_wait_seconds(ns(wait=True)), float("inf"))
            self.assertEqual(dmctl.lock_wait_seconds(ns(wait=True, wait_timeout=5)), 5)
        with unittest.mock.patch.dict(os.environ, {"DMCTL_LOCK_WAIT": "42"}):
            self.assertEqual(dmctl.lock_wait_seconds(ns()), 42)
        with unittest.mock.patch.dict(os.environ, {"DMCTL_LOCK_WAIT": "inf"}):
            self.assertEqual(dmctl.lock_wait_seconds(ns()), float("inf"))
        with (
            unittest.mock.patch.dict(os.environ, {"DMCTL_LOCK_WAIT": "soon"}),
            self.assertRaises(SystemExit),
        ):
            dmctl.lock_wait_seconds(ns())

    def test_parser(self) -> None:
        ap = dmctl.build_parser()
        a = ap.parse_args(["--wait", "--wait-timeout", "9", "lock", "take"])
        self.assertTrue(a.wait)
        self.assertEqual(a.wait_timeout, 9)
        a = ap.parse_args(["lock", "take", "--wait", "--timeout", "7"])
        self.assertTrue(a.wait)
        self.assertEqual(a.wait_timeout, 7)
        a = ap.parse_args(["--wait", "lock", "take"])
        self.assertTrue(a.wait, "the subcommand does not reset the global option")


class CliTest(unittest.TestCase):
    """Real processes: `dmctl lock …` against each other through the lock file."""

    def setUp(self) -> None:
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.env = {
            **os.environ,
            "XDG_RUNTIME_DIR": d.name,
            "DMCTL_LOCK": "",
            "DMCTL_LOCK_WAIT": "",
        }
        self.procs: list[subprocess.Popen[str]] = []
        self.addCleanup(self.reap)

    def reap(self) -> None:
        for p in self.procs:
            if p.poll() is None:
                p.kill()
            p.wait()
            for f in (p.stdout, p.stderr):
                if f:
                    f.close()

    def dm(self, *args: str, wait: bool = True) -> subprocess.Popen[str]:
        p = subprocess.Popen(
            [sys.executable, str(DMCTL), "--serial", SERIAL, *args],
            env=self.env,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.procs.append(p)
        return p

    def run_dm(self, *args: str, timeout: float = 30) -> tuple[int, str, str]:
        p = self.dm(*args)
        out, err = p.communicate(timeout=timeout)
        return p.returncode, out, err

    def wait_held(self) -> None:
        for _ in range(100):
            if self.run_dm("lock", "status", "--json")[1].find('"held": true') >= 0:
                return
            time.sleep(0.1)
        self.fail("the first process never took the lease")

    def test_status_and_who(self) -> None:
        self.assertEqual(self.run_dm("lock", "status")[:2], (0, "free\n"))
        self.assertEqual(self.run_dm("lock", "who")[:2], (0, "free\n"))
        rc, out, _ = self.run_dm("lock", "take", "--who", "agent A")
        self.assertEqual(rc, 0)
        tok = out.strip()
        rc, out, _ = self.run_dm("lock", "status")
        self.assertEqual(rc, 75, "held by someone else")
        self.assertIn("agent A", out)
        info = json.loads(self.run_dm("lock", "status", "--json")[1])
        self.assertTrue(info["held"])
        self.assertEqual(info["lease"]["who"], "agent A")
        self.assertFalse(info["lease"]["mine"])
        self.assertNotIn(tok, json.dumps(info), "the token is not shown")
        rc, out, _ = self.run_dm("--lock", tok, "lock", "status")
        self.assertEqual(rc, 0, "the holder's own token")
        self.assertIn("this session", out)

    def test_second_process_waits_and_goes_through(self) -> None:
        first = self.dm(
            "lock",
            "run",
            "--who",
            "first",
            "--",
            sys.executable,
            "-c",
            "import time; time.sleep(2)",
        )
        self.wait_held()
        t0 = time.monotonic()
        second = self.dm("lock", "take", "--who", "second", "--wait", "--timeout", "30")
        out, err = second.communicate(timeout=30)
        self.assertEqual(second.returncode, 0, err)
        self.assertTrue(out.strip(), "the token")
        self.assertGreater(time.monotonic() - t0, 0.5, "it did wait")
        self.assertIn("waiting for the Mate", err)
        self.assertIn("first", err, "who holds it")
        self.assertIn("since", err)
        first.communicate(timeout=30)
        self.assertEqual(self.run_dm("lock", "status")[1].count("second"), 1)

    def test_global_wait_for_a_guarded_command(self) -> None:
        """`dmctl --wait lock check` (the guard every state-changing command runs) waits too."""
        first = self.dm(
            "lock", "run", "--", sys.executable, "-c", "import time; time.sleep(2)"
        )
        self.wait_held()
        rc, _, err = self.run_dm("--wait", "--wait-timeout", "30", "lock", "check")
        self.assertEqual(rc, 0, err)
        self.assertIn("waiting for the Mate", err)
        first.communicate(timeout=30)

    def test_env_wait(self) -> None:
        first = self.dm(
            "lock", "run", "--", sys.executable, "-c", "import time; time.sleep(2)"
        )
        self.wait_held()
        self.env["DMCTL_LOCK_WAIT"] = "30"
        rc, _, err = self.run_dm("lock", "check")
        self.assertEqual(rc, 0, err)
        first.communicate(timeout=30)

    def test_timeout_is_a_clear_error(self) -> None:
        rc, _, _ = self.run_dm("lock", "take", "--who", "agent A")
        self.assertEqual(rc, 0)
        t0 = time.monotonic()
        rc, _, err = self.run_dm("lock", "take", "--wait", "--timeout", "1.5")
        self.assertEqual(rc, 75)
        self.assertIn("gave up after 1.5 s", err)
        self.assertIn("agent A", err)
        self.assertGreaterEqual(time.monotonic() - t0, 1.4)
        rc, _, err = self.run_dm("lock", "take")
        self.assertEqual(rc, 75, "without --wait: refused at once")
        self.assertIn("--wait", err, "it says how to wait")

    def test_killed_holder_frees_it_for_the_waiter(self) -> None:
        first = self.dm(
            "lock", "run", "--who", "doomed", "--", sys.executable, "-c",
            "import time; time.sleep(8)",
        )  # fmt: skip
        self.wait_held()
        second = self.dm("lock", "take", "--wait", "--timeout", "30")
        time.sleep(1.2)
        self.assertIsNone(second.poll(), "still waiting")
        first.kill()  # `lock run` dies; its lease is bound to its pid
        first.wait()  # reaped, as its parent would (a zombie still answers kill -0)
        _, err = second.communicate(timeout=30)
        self.assertEqual(second.returncode, 0, err)
        self.assertIn("doomed", err)


if __name__ == "__main__":
    unittest.main()
