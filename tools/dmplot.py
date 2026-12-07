#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["matplotlib==3.11.2", "numpy==2.5.5"]
# ///
"""dmplot — render a Debug Mate sample stream CSV to a PNG (current on a log axis + voltage).

    tools/dmctl.py stream --csv run.csv --duration 10 && tools/dmplot.py run.csv
    tools/dmctl.py plot --duration 10 -o run.png        # the same in one step

Input: the CSV written by `dmctl stream --csv` (t_s,current_A,voltage_V,range,flags).
Every sample is used: long recordings are binned per output pixel column into min / max
(shaded envelope) and mean (line), so short spikes stay visible.
"""

from __future__ import annotations

import argparse
import sys

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
import numpy as np

FLOOR_A = 1e-7  # log axis floor (noise around zero would otherwise go to -inf)


def si(value: float, unit: str) -> str:
    a = abs(value)
    if a == 0:
        return f"0 {unit}"
    for scale, prefix in ((1.0, ""), (1e-3, "m"), (1e-6, "µ"), (1e-9, "n")):
        if a >= scale * 0.99995 or scale == 1e-9:
            return f"{value / scale:.4g} {prefix}{unit}"
    return f"{value} {unit}"


def binned(t: np.ndarray, y: np.ndarray, bins: int):
    """Per-bin (t_mid, min, max, mean); no binning when there are fewer samples than bins."""
    if len(t) <= bins:
        return t, y, y, y
    edges = np.linspace(0, len(t), bins + 1).astype(int)
    starts = edges[:-1]
    counts = np.diff(edges)
    mn = np.minimum.reduceat(y, starts)
    mx = np.maximum.reduceat(y, starts)
    mean = np.add.reduceat(y, starts) / counts
    tm = t[np.minimum(starts + counts // 2, len(t) - 1)]
    return tm, mn, mx, mean


def plot(csv: str, out: str, title: str | None = None, width_px: int = 1600) -> str:
    d = np.loadtxt(csv, delimiter=",", skiprows=1, ndmin=2)
    if not len(d):
        raise SystemExit(f"ERROR: {csv}: no samples")
    t, i, u = d[:, 0], d[:, 1], d[:, 2]
    dur = float(t[-1] - t[0]) if len(t) > 1 else 0.0
    # Charge by trapezoidal integration of every sample (the same idea as the firmware's statistics).
    q_As = float(np.trapezoid(i, t)) if len(t) > 1 else 0.0
    mean_A = q_As / dur if dur > 0 else float(i.mean())
    rate = (len(t) - 1) / dur if dur > 0 else 0.0

    dpi = 100
    fig, (ax_i, ax_u) = plt.subplots(
        2,
        1,
        figsize=(width_px / dpi, 7.5),
        dpi=dpi,
        sharex=True,
        gridspec_kw={"height_ratios": [3, 1]},
    )
    tm, mn, mx, mean = binned(t, i, width_px)
    ax_i.fill_between(
        tm,
        np.maximum(mn, FLOOR_A),
        np.maximum(mx, FLOOR_A),
        color="#1D5A92",
        alpha=0.5,
        linewidth=0,
        label="min .. max",
        step="mid",
    )
    ax_i.plot(
        tm, np.maximum(mean, FLOOR_A), color="#0B2E4F", linewidth=0.9, label="mean"
    )
    ax_i.axhline(
        mean_A,
        color="#E6542F",
        linewidth=0.8,
        linestyle="--",
        label=f"avg {si(mean_A, 'A')}",
    )
    ax_i.set_yscale("log")
    ax_i.set_ylabel("current [A]")
    ax_i.grid(True, which="major", alpha=0.4)
    ax_i.grid(True, which="minor", alpha=0.12)
    ax_i.legend(loc="upper right", fontsize=8)

    tu, _, _, mu = binned(t, u, width_px)
    ax_u.plot(tu, mu, color="#2F8E3E", linewidth=0.9)
    ax_u.set_ylabel("voltage [V]")
    ax_u.set_xlabel("time [s]")
    ax_u.grid(True, alpha=0.4)

    stats = (
        f"{dur:.3f} s, {len(t)} samples ({rate:.0f} S/s)   avg {si(mean_A, 'A')}   "
        f"peak {si(float(i.max()), 'A')}   min {si(float(i.min()), 'A')}   "
        f"Q {si(q_As / 3600, 'Ah')}   U {si(float(u.mean()), 'V')}"
    )
    fig.suptitle(title or csv, fontsize=11)
    ax_i.set_title(stats, fontsize=9)
    fig.tight_layout()
    fig.savefig(out)
    plt.close(fig)
    return stats


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("csv", help="CSV from dmctl stream --csv")
    ap.add_argument("-o", "--out", help="PNG (default: the CSV name with .png)")
    ap.add_argument("--title", help="plot title (default: the CSV name)")
    ap.add_argument(
        "--width", type=int, default=1600, help="image width in px (default 1600)"
    )
    args = ap.parse_args()
    out = args.out or (args.csv.rsplit(".", 1)[0] + ".png")
    stats = plot(args.csv, out, args.title, args.width)
    print(f"{out}: {stats}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
