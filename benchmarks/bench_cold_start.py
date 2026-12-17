"""Cold-start benchmark: tox-rs vs Python tox (or Python interpreter startup)."""

from __future__ import annotations

import shutil
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def bench(cmd: list[str], cwd: Path, runs: int = 5) -> float:
    times = []
    for _ in range(runs):
        t0 = time.perf_counter()
        subprocess.run(cmd, cwd=str(cwd), capture_output=True, check=True)
        times.append((time.perf_counter() - t0) * 1000)
    return round(sorted(times)[len(times) // 2], 2)


def main() -> None:
    bin_path = ROOT / "target" / "release" / ("tox-rs.exe" if shutil.which("cmd") else "tox-rs")
    if not bin_path.exists():
        bin_path = ROOT / "target" / "debug" / ("tox-rs.exe" if shutil.which("cmd") else "tox-rs")
    if not bin_path.exists():
        raise SystemExit("Build tox-rs first: cargo build --release")

    ex = ROOT / "examples"
    rs_list_ms = bench([str(bin_path), "-l", "-r", str(ex)], ROOT)
    rs_dry_ms = bench([str(bin_path), "--dry-run", "--json", "-r", str(ex)], ROOT)
    print(f"tox-rs --list median:     {rs_list_ms} ms")
    print(f"tox-rs --dry-run median:  {rs_dry_ms} ms")

    tox_bin = shutil.which("tox")
    if tox_bin:
        py_list_ms = bench([tox_bin, "-l"], ex)
        print(f"python tox -l median:     {py_list_ms} ms")
        print(f"speedup (--list):         {round(py_list_ms / max(rs_list_ms, 0.01), 2)}x")
    else:
        print("python `tox` not installed on PATH; install `tox` to compare side-by-side.")


if __name__ == "__main__":
    main()
