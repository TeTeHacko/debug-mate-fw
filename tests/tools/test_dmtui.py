"""Host tests for tools/dmtui.py: the Textual app driven headless (App.run_test) against a fake Mate.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmtui.py python -m unittest discover -s tests/tools -p 'test_dmtui.py'
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

from test_dmctl import FakeMate

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("dmtui", ROOT / "tools/dmtui.py")
assert _spec and _spec.loader
dmtui = importlib.util.module_from_spec(_spec)
sys.modules["dmtui"] = dmtui
_spec.loader.exec_module(dmtui)

LOG = [(i, 1000 * i, 0, f"line {i}") for i in range(5)] + [(5, 6000, 0, "xiao> ")]


async def settle(pilot, app) -> None:
    """Wait until the poll worker(s) have run and their results are shown."""
    for _ in range(50):
        await pilot.pause(0.05)
        if app.status is not None:
            break
    await app.workers.wait_for_complete()
    await pilot.pause(0.05)


class Tui(unittest.IsolatedAsyncioTestCase):
    async def test_shows_power_stats_log_and_open_line(self) -> None:
        mate = FakeMate(list(LOG))
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            self.assertIn("9f5c966", app.sub_title)
            self.assertEqual(
                [x.split(" ", 1)[1] for x in app.log_lines],
                [f"line {i}" for i in range(5)],
            )
            open_row = app.query_one("#open")
            self.assertEqual(
                str(open_row.render()), "xiao> ", "the unfinished prompt is shown apart"
            )
            self.assertIn("7.2 mA", str(app.query_one("#power").render()))
            self.assertIn("GROVE · 115200 Bd", str(app.query_one("#uart").render()))
            self.assertEqual(len(app.query_one("#graph").data), 2)
            # Polling again adds nothing (no new lines), the open line is not duplicated.
            app.poll()
            await settle(pilot, app)
            self.assertEqual(len(app.log_lines), 5)

    async def test_ctrl_c_quits(self) -> None:
        """GNU Screen's flow control eats ctrl+q: ctrl+c must quit too, even with the console focused."""
        mate = FakeMate(list(LOG))
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            await pilot.press("ctrl+c")
            await pilot.pause(0.05)
            self.assertFalse(app.is_running)

    async def test_console_line_and_commands(self) -> None:
        mate = FakeMate(list(LOG))
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            await pilot.click("#cmd")
            for text in (
                "help",
                "/eol crlf",
                "info",
                "/target xiao",
                "/baud 9600",
                "/reset",
            ):
                app.query_one("#cmd").value = text
                await pilot.press("enter")
                await settle(pilot, app)
            self.assertEqual(mate.uart_out, [b"help\n", b"info\r\n"])
            d = dmtui.dmctl
            self.assertIn((d.SET_TARGET, 0, 0), mate.out)
            self.assertIn((d.SET_BAUD, 9600, 0), mate.out)
            self.assertIn((d.RESET_STATS, 0, 0), mate.out)
            # History: up recalls the last line, up again the one before.
            await pilot.press("up")
            self.assertEqual(app.query_one("#cmd").value, "/reset")
            await pilot.press("up")
            self.assertEqual(app.query_one("#cmd").value, "/baud 9600")
            await pilot.press("down", "down")
            self.assertEqual(app.query_one("#cmd").value, "")

    async def test_port_and_device_commands(self) -> None:
        mate = FakeMate(list(LOG))
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            for text in (
                "/mode io",
                "/io output",
                "/out 0",
                "/role sniff",
                "/comp raw",
                "/wheel inverted",
                "/loopback on",
                "/pins",
                "/diag",
            ):
                app.query_one("#cmd").value = text
                await pilot.press("enter")
                await settle(pilot, app)
            d = dmtui.dmctl
            self.assertIn((2, 0), mate.port_req, "/mode io")
            self.assertIn((2, 3), mate.port_req, "/io output")
            self.assertIn((d.IO_OUT, 0, 0), mate.out)
            self.assertIn((1, 0x100), mate.port_req, "/role sniff = I2C sniff")
            self.assertIn((d.COMP, 1, 0), mate.out)
            self.assertEqual(mate.prefs[5], 1, "/wheel inverted")
            self.assertIn((d.LOOPBACK, 1, 0), mate.out, "/loopback on")
            self.assertTrue(
                any(x.startswith("D4   P0.04  TWIM0") for x in app.log_lines),
                "/pins table",
            )
            self.assertTrue(
                any("last reset: panic" in x for x in app.log_lines), "/diag"
            )
            self.assertEqual(mate.uart_out, [], "commands never reach the target")

    async def test_clear_and_timestamps(self) -> None:
        mate = FakeMate(list(LOG))
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            await pilot.press("ctrl+l")
            self.assertEqual(list(app.log_lines), [])
            mate.log.append((6, 7000, 0, "next"))
            mate.log.append((7, 8000, 0, "xiao> "))
            app.query_one("#cmd").value = "/ts"
            await pilot.press("enter")
            app.poll()
            await settle(pilot, app)
            self.assertEqual(
                list(app.log_lines),
                ["xiao> ", "next"],
                "cleared lines stay away, no timestamps",
            )

    async def test_offline_and_reconnect(self) -> None:
        devices: list[FakeMate | None] = [None]

        def connect() -> FakeMate | None:
            return devices.pop(0) if devices else FakeMate(list(LOG))

        app = dmtui.DmTui(connect, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await app.workers.wait_for_complete()
            await pilot.pause(0.05)
            self.assertIn("OFFLINE", app.sub_title)
            app.poll()
            await settle(pilot, app)
            self.assertIn("9f5c966", app.sub_title, "found on the next poll")


class TuiRobustness(unittest.IsolatedAsyncioTestCase):
    async def test_mate_resetting_mid_session(self) -> None:
        """A device half-way through a reset (no langid → ValueError) is offline, not a crash;
        the panels say so; it comes back on a later poll."""
        good = FakeMate(list(LOG))

        class Resetting(FakeMate):
            def ctrl_transfer(self, *a, **k):
                raise ValueError("The device has no langid")

        devices = [good, Resetting([])]

        def connect():
            return devices.pop(0) if devices else FakeMate(list(LOG))

        app = dmtui.DmTui(connect, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            app.link.drop()  # the Mate reset: the next connect finds the half-ready device
            app.poll()
            await app.workers.wait_for_complete()
            await pilot.pause(0.05)
            self.assertIn("OFFLINE", app.sub_title)
            self.assertIn("offline", str(app.query_one("#power").render()))
            self.assertIn("──── Mate offline ────", app.log_lines)
            app.poll()
            await settle(pilot, app)
            self.assertIn("9f5c966", app.sub_title, "back")

    async def test_brackets_in_target_text(self) -> None:
        """Target output is not markup: '[red]' / '[/]' are shown literally, no MarkupError."""
        lines = [(0, 100, 0, "[bold]x[/] and [/red] y"), (1, 200, 0, "prompt [/]> ")]
        mate = FakeMate(lines)
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            self.assertEqual(str(app.query_one("#open").render()), "prompt [/]> ")
            self.assertTrue(app.log_lines[0].endswith("[bold]x[/] and [/red] y"))

    async def test_log_view_is_bounded(self) -> None:
        mate = FakeMate([])
        app = dmtui.DmTui(lambda: mate, period=60)
        async with app.run_test(size=(120, 40)) as pilot:
            await settle(pilot, app)
            seq = 0
            while seq < dmtui.LOG_MAX + 400:  # lines arrive in batches between polls
                mate.log.extend(
                    (seq + i, seq + i, 0, f"l{seq + i}") for i in range(150)
                )
                seq += 150
                app.poll()
                await settle(pilot, app)
            self.assertEqual(len(app.log_lines), dmtui.LOG_MAX)
            self.assertTrue(
                app.log_lines[-1].endswith(f"l{seq - 2}"),
                "newest kept (last one is open)",
            )


class LogState(unittest.TestCase):
    def test_restart_and_open_line(self) -> None:
        s = dmtui.LogState()
        lines = [
            {"seq": 1, "t_ms": 10, "cont": False, "open": False, "text": "a"},
            {"seq": 2, "t_ms": 20, "cont": False, "open": True, "text": "> "},
        ]
        new, open_line, restarted = s.update(
            {"lines": lines, "uptime_ms": 5000}, now=1005.0
        )
        self.assertEqual([x["text"] for x in new], ["a"])
        self.assertEqual(open_line["text"], "> ")
        self.assertFalse(restarted)
        self.assertEqual(s.last_seq, 1, "the open line is fetched again")
        boot = s.boot
        _, _, restarted = s.update({"lines": [], "uptime_ms": 6000}, now=1006.1)
        self.assertFalse(restarted)
        self.assertEqual(s.boot, boot, "boot time fixed once (no jitter)")
        _, _, restarted = s.update({"lines": [], "uptime_ms": 300}, now=1007.0)
        self.assertTrue(restarted)
        self.assertEqual(s.last_seq, -1, "numbering starts over after a restart")

    def test_restart_while_away_longer_than_it_was_up(self) -> None:
        """Up 10 s, then gone for a minute: back with 30 s of uptime — more than before, yet a
        new boot (the boot time moved by ~40 s)."""
        s = dmtui.LogState()
        line = {"seq": 50, "t_ms": 9000, "cont": False, "open": False, "text": "old"}
        s.update({"lines": [line], "uptime_ms": 10000}, now=1010.0)
        self.assertEqual(s.last_seq, 50)
        _, _, restarted = s.update({"lines": [], "uptime_ms": 30000}, now=1070.0)
        self.assertTrue(restarted, "boot time jumped")
        self.assertEqual(s.last_seq, -1)
        new, _, _ = s.update(
            {
                "lines": [
                    {
                        "seq": 3,
                        "t_ms": 29000,
                        "cont": False,
                        "open": False,
                        "text": "new",
                    }
                ],
                "uptime_ms": 31000,
            },
            now=1071.0,
        )
        self.assertEqual(
            [x["text"] for x in new], ["new"], "the new boot's low numbers are read"
        )

    def test_clock_drift_is_followed(self) -> None:
        s = dmtui.LogState()
        s.update({"lines": [], "uptime_ms": 0}, now=1000.0)
        restarted = False
        for h in range(1, 25):  # a day, the two clocks drifting 2 s in total
            _, _, r = s.update(
                {"lines": [], "uptime_ms": h * 3600_000}, now=1000.0 + h * 3600 + h / 12
            )
            restarted |= r
        self.assertFalse(restarted, "slow drift is not a restart")


if __name__ == "__main__":
    unittest.main()
