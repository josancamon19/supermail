"""Measure two local Mac builds with empty profiles, without signing in."""

import argparse
import ctypes
import datetime as dt
import json
import math
import os
from pathlib import Path
import platform
import plistlib
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
HOME = Path.home()
MIB = 1024**2


def bundle(app):
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    files = [p.stat() for p in app.rglob("*") if p.is_file() and not p.is_symlink()]
    return {
        "version": info["CFBundleShortVersionString"],
        "allocatedMiB": round(
            int(subprocess.check_output(["du", "-sk", str(app)]).split()[0]) / 1024, 3
        ),
        "files": len(files),
        "sizeMiB": round(sum(s.st_size for s in files) / MIB, 3),
    }, app / "Contents/MacOS" / info["CFBundleExecutable"]


def meter(work):
    lib = work / "observe.dylib"
    subprocess.run(
        [
            "xcrun",
            "clang",
            "-O2",
            "-fobjc-arc",
            "-dynamiclib",
            "-framework",
            "AppKit",
            "-framework",
            "CoreGraphics",
            "-Wno-deprecated-declarations",
            str(HERE / "window-probe.m"),
            "-o",
            str(lib),
        ],
        check=True,
    )
    functions = ctypes.CDLL(str(lib))
    functions.appkit_finished.argtypes = [ctypes.c_int]
    functions.sample_main.argtypes = [ctypes.c_int] + [
        ctypes.POINTER(ctypes.c_double)
    ] * 3
    functions.close_test_app.argtypes = [ctypes.c_int]
    functions.close_test_app.restype = None
    return functions


def timed(probe, exe):
    with tempfile.TemporaryDirectory(prefix="smtest-", dir="/tmp") as d:
        profile = Path(d).resolve()
        for sub in (
            "Library/Application Support",
            "Library/Caches",
            "Library/Preferences",
            "tmp",
            "profile",
        ):
            (profile / sub).mkdir(parents=True, exist_ok=True, mode=0o700)
        env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(profile),
            "CFFIXED_USER_HOME": str(profile),
            "TMPDIR": str(profile / "tmp") + "/",
            "SUPERMAIL_HOME": str(profile / "profile"),
            "LANG": "en_US.UTF-8",
        }
        # Both applications use fresh homes with their ordinary native sandboxes.
        # Electron has its own profile override. No OAuth grant is provided.
        opts = [str(exe)]
        if exe.name == "Superhuman":
            # Skip first-install OS integrations. Both are flags indicating
            # that the app already offered a choice, in this disposable profile.
            (profile / "profile" / "config.json").write_text(
                json.dumps(
                    {"enabledOpenAtLogin": True, "setAsDefaultClientOnInstall": True}
                )
            )
            opts += [
                "--user-data-dir=" + str(profile / "profile"),
                "--no-default-browser-check",
            ]
        started = time.monotonic()
        proc = subprocess.Popen(
            opts,
            env=env,
            cwd=profile,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        try:
            while not probe.appkit_finished(proc.pid):
                if proc.poll() is not None:
                    raise RuntimeError(
                        f"{exe.name} exited before AppKit finished launching ({proc.returncode})"
                    )
                if time.monotonic() - started > 12:
                    raise RuntimeError(
                        f"{exe.name} did not signal launch completion within 12 seconds"
                    )
                time.sleep(0.002)
            first = (time.monotonic() - started) * 1000
            time.sleep(1.5)
            if not probe.appkit_finished(proc.pid):
                raise RuntimeError("App closed before sampling")
            rss, physical, cpu = [ctypes.c_double() for _ in range(3)]
            if not probe.sample_main(
                proc.pid, ctypes.byref(rss), ctypes.byref(physical), ctypes.byref(cpu)
            ):
                raise RuntimeError("Could not read main process counters")
            return {
                "appkitMs": round(first, 2),
                "mainPhysicalMiB": round(physical.value, 2),
                "mainRssMiB": round(rss.value, 2),
                "mainCpuMs": round(cpu.value, 2),
            }
        finally:
            if proc.poll() is None:
                probe.close_test_app(proc.pid)
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.terminate()
                    try:
                        proc.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
            time.sleep(0.25)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--supermail", default=HERE.parent / "dist/Supermail.app", type=Path
    )
    parser.add_argument(
        "--superhuman", default=Path("/Applications/Superhuman.app"), type=Path
    )
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != "darwin" or not 1 <= args.runs <= 100:
        parser.error("Run on macOS with 1 to 100 repetitions.")
    apps = {
        "Supermail": args.supermail.resolve(),
        "Superhuman": args.superhuman.resolve(),
    }
    data = {
        "measuredAt": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "macOS": platform.mac_ver()[0],
        "chip": subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
        ).strip(),
        "runs": args.runs,
        "apps": {},
    }
    bins = {}
    for app, path in apps.items():
        d, exe = bundle(path)
        if exe.name != app:
            raise RuntimeError("Unexpected executable")
        if (
            subprocess.run(["pgrep", "-x", app], stdout=subprocess.DEVNULL).returncode
            == 0
        ):
            raise RuntimeError(f"Quit {app} before running the comparison.")
        bins[app] = exe
        data["apps"][app] = {**d, "samples": []}
    with tempfile.TemporaryDirectory() as folder:
        probe = meter(Path(folder))
        probe.appkit_finished(os.getpid())
        for i in range(args.runs + 1):
            for app in list(apps) if i % 2 == 0 else list(reversed(apps)):
                reading = timed(probe, bins[app])
                print("Warm-up" if i == 0 else i, app, reading, flush=True)
                if i:
                    data["apps"][app]["samples"].append(reading)
    for d in data["apps"].values():
        for key in d["samples"][0]:
            values = sorted(s[key] for s in d["samples"])
            d[key] = {
                p: values[math.ceil(len(values) * q) - 1]
                for p, q in [("p50", 0.5), ("p95", 0.95), ("p99", 0.99)]
            }
    args.output.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()
