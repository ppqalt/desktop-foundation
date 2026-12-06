#!/usr/bin/env python3
"""Finite sidebar benchmarks. Qt swaps/native placements are not scanout proof."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[3]


def wait_for(predicate, seconds=15):
    until = time.monotonic() + seconds
    while not predicate():
        if time.monotonic() > until:
            raise RuntimeError("Private benchmark readiness timed out")
        time.sleep(.025)


def service_command(unit, env, nice, weight, command):
    return ["systemd-run", "--user", "--quiet", "--wait", "--pipe", "--collect",
            "--unit=" + unit, "-p", "Nice=" + str(nice), "-p", "CPUWeight=" + str(weight),
            "env", "-u", "DBUS_SESSION_BUS_ADDRESS", "-u", "DBUS_SYSTEM_BUS_ADDRESS", "-u", "DISPLAY", "-u", "QT_QUICK_BACKEND", "-u", "LIBGL_ALWAYS_SOFTWARE", "-u", "__EGL_VENDOR_LIBRARY_FILENAMES", *[k + "=" + v for k, v in env.items()], *command]


@contextlib.contextmanager
def environment(args):
    children, streams = [], []
    with tempfile.TemporaryDirectory(prefix="df-sidebar-bench-") as temporary:
        base = Path(temporary)
        (base / "runtime").mkdir(mode=0o700)
        env = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "USER", "LOGNAME") if k in os.environ}
        env.update(HOME=str(base), XDG_RUNTIME_DIR=str(base / "runtime"),
                   XDG_STATE_HOME=str(base / "state"), XDG_CONFIG_HOME=str(base / "config"),
                   XDG_CACHE_HOME=str(base / "cache"), QT_QPA_PLATFORMTHEME="basic",
                   DF_FOUNDATION_ROOT=str(base), DF_BENCH_COUNT=str(args.count),
                   DF_BENCH_RETAIN=str(int(args.retain)))

        def spawn(command, name, child_env=None):
            stream = (base / (name + ".log")).open("w")
            streams.append(stream)
            child = subprocess.Popen(command, env=env if child_env is None else child_env, stdout=stream, stderr=subprocess.STDOUT,
                                     start_new_session=True)
            children.append(child)
            return child

        try:
            if args.live:
                display = os.environ["WAYLAND_DISPLAY"]
                env.update(WAYLAND_DISPLAY=display if display.startswith("/") else
                           os.environ["XDG_RUNTIME_DIR"] + "/" + display,
                           NIRI_SOCKET=os.environ["NIRI_SOCKET"], QT_QPA_PLATFORM="wayland")
            else:
                spawn(["weston", "--backend=headless", "--renderer=gl", "--shell=kiosk-shell.so",
                       "--no-config", "--socket=outer", "--width=2560", "--height=1440",
                       "--refresh-rate=280000"], "weston")
                wait_for(lambda: (base / "runtime/outer").exists())
                config = base / "niri.kdl"
                config.write_text('environment { QT_QPA_PLATFORMTHEME "basic"; }\n' +
                                  ('layer-rule { match namespace="^desktop-foundation:monitor$"; slide-from "right"; }\n' if args.scene else '') +
                                  ('debug { vulkan-renderer; }\n' if args.renderer == 'vulkan' else ''))
                env["WAYLAND_DISPLAY"] = "outer"
                spawn([str(args.compositor), "--config", str(config)], "niri")
                wait_for(lambda: any((base / "runtime").glob("niri.*.sock")))
                wait_for(lambda: any(p for p in (base / "runtime").glob("wayland-*") if not p.name.endswith(".lock")))
                env.update(NIRI_SOCKET=str(next((base / "runtime").glob("niri.*.sock"))),
                           WAYLAND_DISPLAY=next(p.name for p in (base / "runtime").glob("wayland-*") if not p.name.endswith(".lock")),
                           QT_QPA_PLATFORM="wayland")
            outputs = json.loads(subprocess.check_output(["niri", "msg", "--json", "outputs"], env=env, text=True))
            if args.load == "cpu":
                for i in range(os.cpu_count() or 1):
                    spawn(["/usr/bin/python3", "-c", "while True: pass"], "cpu-" + str(i))
            elif args.load == "gpu":
                # Load the same GPU through an isolated headless display; never
                # insert a stress window into the owner's workspace.
                spawn(["weston", "--backend=headless", "--renderer=gl", "--shell=kiosk-shell.so", "--no-config", "--socket=gpu-load", "--width=8192", "--height=8192", "--refresh-rate=280000"], "gpu-compositor")
                wait_for(lambda: (base / "runtime/gpu-load").exists())
                spawn(["vkcube", "--wsi", "wayland", "--present_mode", "2", "--width", "8192", "--height", "8192"], "gpu", dict(env, WAYLAND_DISPLAY="gpu-load"))
            if args.load != "idle":
                time.sleep(2)
                if any(c.poll() is not None for c in children):
                    raise RuntimeError("Load generator or private compositor exited")
            yield base, env, outputs
        finally:
            for child in reversed(children):
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGTERM)
                    try:
                        child.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        os.killpg(child.pid, signal.SIGKILL)
                        child.wait()
            for stream in streams:
                stream.close()


def qml_runs(args, base, env):
    (base / "shell").symlink_to(args.shell.resolve(), target_is_directory=True)
    (base / "theme").symlink_to(ROOT / "theme", target_is_directory=True)
    shutil.copyfile(Path(__file__).with_name("fixture.qml"), base / "shell.qml")
    backend = base / "native/foundation/target/release/desktop-foundationctl"
    backend.parent.mkdir(parents=True)
    backend.write_text('#!/bin/sh\ncase "$*" in *wallpapers*list*) echo \'{"images":[],"current":""}\';; *) echo \'{"success":true}\';; esac\n')
    backend.chmod(0o700)
    (base / "scripts").mkdir()
    helper = base / "scripts/foundation"
    helper.write_text('#!/bin/sh\necho \'{"reducedMotion":false}\'\n')
    helper.chmod(0o700)
    runs = []
    for _ in range(args.runs):
        unit = "df-sidebar-bench-" + uuid.uuid4().hex
        command = service_command(unit, env, args.nice, args.weight, ["quickshell", "--path", str(base)])
        try:
            result = subprocess.run(command, input="", capture_output=True, text=True, timeout=args.count * 5 + 20)
        except subprocess.TimeoutExpired as error:
            raise RuntimeError((error.stdout or b"").decode()[-8000:]) from None
        finally:
            subprocess.run(["systemctl", "--user", "stop", unit], capture_output=True)
        text = result.stdout + result.stderr
        found = [json.loads(line.split("SIDEBAR_SAMPLE ", 1)[1]) for line in text.splitlines() if "SIDEBAR_SAMPLE " in line]
        if result.returncode or "SIDEBAR_DONE" not in text or len(found) != args.count or any(s in text for s in ("SIDEBAR_ERROR", "Failed to load", "TypeError", "ReferenceError")):
            raise RuntimeError(text[-12000:])
        runs.append(found)
    return runs


def request(path, action):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(path))
        client.sendall((json.dumps(action) + "\n").encode())
        response = json.loads(client.makefile("r").readline())
        if not response.get("ok"):
            raise RuntimeError(response)
        return response


def native_runs(args, base, env):
    source = Path(os.environ["XDG_STATE_HOME"]) if "XDG_STATE_HOME" in os.environ else Path.home() / ".local/state"
    source = source / "desktop-foundation/theme/current"
    target = base / "state/desktop-foundation/theme/current"
    for leaf in ("terminal/kitty/colors.conf", "btop/desktop-foundation.theme", "shell-palette.json"):
        path = target / leaf
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / leaf, path)
    env["DF_SIDEBAR_TRACE"] = "1"
    subprocess.run([str(args.monitor_binary), "--root", str(args.monitor_root), "monitor", "prepare"], env=env, check=True, capture_output=True, timeout=20)
    control = base / "runtime/desktop-foundation-monitor/control.sock"
    runs = []
    for run in range(args.runs):
        unit = "desktop-foundation-monitor-bench-" + uuid.uuid4().hex
        log = base / ("native-" + str(run) + ".log")
        samples = []
        process = None

        def start():
            nonlocal process
            mode = "serve-warm" if args.retain else "serve"
            command = service_command(unit, env, args.nice, args.weight,
                                      [str(args.monitor_binary), "--root", str(args.monitor_root), "monitor", mode])
            stream = log.open("a")
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT)
            stream.close()
            wait_for(lambda: control.exists() or process.poll() is not None)
            if process.poll() is not None:
                raise RuntimeError(log.read_text())
            wait_for(lambda: request(control, "status")["state"] in ("closed", "open"))

        try:
            if args.retain:
                start()
            def capture(name):
                if args.capture_dir and run == 0:
                    args.capture_dir.mkdir(parents=True, exist_ok=True)
                    subprocess.run(["grim", str(args.capture_dir / (name + ".png"))], env=env, check=True, capture_output=True)
            if args.retain:
                capture("before")
            for trial in range(args.count):
                started = time.monotonic_ns()
                if not args.retain:
                    start()
                else:
                    request(control, "toggle")
                    time.sleep(.32)  # No observer polling during the timed animation.
                state = request(control, "status")
                if state["state"] != "open":
                    raise RuntimeError({"state": state, "log": log.read_text()[-6000:]})
                if args.retain and state.get("paused"):
                    raise RuntimeError("Visible btop was left stopped")
                if args.scene and state.get("renderer") != "scene":
                    raise RuntimeError("Requested scene animation silently used the legacy surface path")
                samples.append({"trial": trial, "requestNs": started, "openAckNs": time.monotonic_ns()})
                if trial == 0:
                    capture("open")
                request(control, "close")
                time.sleep(.3)
                if args.retain:
                    state = request(control, "status")
                    if state["state"] != "closed" or not state["paused"]:
                        raise RuntimeError("Hidden sampler was not parked")
                    if trial == 0:
                        capture("closed")
                else:
                    process.wait(timeout=5)
                    process = None
            idle = None
            if args.retain:
                main_pid = int(subprocess.check_output(["systemctl", "--user", "show", "--property=MainPID", "--value", unit], text=True))
                renderer = int(Path(f"/proc/{main_pid}/task/{main_pid}/children").read_text().split()[0])
                sampler = next(int(pid) for pid in Path(f"/proc/{renderer}/task/{renderer}/children").read_text().split()
                               if Path(f"/proc/{pid}/comm").read_text().strip() == "btop")
                def ticks():
                    fields = Path(f"/proc/{sampler}/stat").read_text().rsplit(')', 1)[1].split()
                    return fields[0], int(fields[11]) + int(fields[12])
                before = ticks()
                time.sleep(.5)
                after = ticks()
                if before[0] != 'T' or after[0] != 'T' or before[1] != after[1]:
                    raise RuntimeError({"error":"Hidden sampler consumed CPU or resumed unexpectedly", "before":before,"after":after,"sampler":sampler,"name":Path(f"/proc/{sampler}/comm").read_text(),"status":request(control,"status"),"trace":log.read_text()[-2000:]})
                idle = {"renderer_pid": renderer, "sampler_state": after[0], "sampler_cpu_ticks_in_half_second": after[1]-before[1]}
            runs.append({"samples": samples, "trace": log.read_text(), "hidden": idle})
        finally:
            subprocess.run(["systemctl", "--user", "stop", unit], capture_output=True)
            if process:
                process.wait(timeout=5)
    return runs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", type=Path, default=ROOT / "shell")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--retain", action="store_true")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--count", type=int, default=10)
    parser.add_argument("--nice", type=int, default=0)
    parser.add_argument("--weight", type=int, default=100)
    parser.add_argument("--load", choices=["idle", "cpu", "gpu"], default="idle")
    parser.add_argument("--live", action="store_true", help="Brief input-transparent test windows on the real display")
    parser.add_argument("--capture-dir", type=Path, help="Capture the first native cycle outside warm timing")
    parser.add_argument("--compositor", type=Path, default=Path("/usr/bin/niri"))
    parser.add_argument("--renderer", choices=["gles", "vulkan"], default="gles")
    parser.add_argument("--scene", action="store_true", help="Require the new compositor scene transform in a private session")
    parser.add_argument("--monitor-binary", type=Path)
    parser.add_argument("--monitor-root", type=Path, default=ROOT)
    args = parser.parse_args()
    if args.scene and args.live:
        parser.error("Scene opt-in config belongs to the private compositor; use a live query after activation")
    if args.monitor_binary:
        args.monitor_binary = args.monitor_binary.resolve()
    args.monitor_root = args.monitor_root.resolve()
    if not 1 <= args.runs <= 20 or not 1 <= args.count <= 100:
        parser.error("Bound runs to 1..20 and count to 1..100")
    with environment(args) as (base, env, outputs):
        runs = native_runs(args, base, env) if args.monitor_binary else qml_runs(args, base, env)
        compositor_log = (base / "niri.log").read_text()[-20000:] if (base / "niri.log").exists() else "active desktop compositor"
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps({"scope": "Qt frameSwapped/native placement submission; not physical scanout",
                                      "nice": args.nice, "weight": args.weight, "retain": args.retain,
                                      "load": args.load, "live": args.live, "outputs": outputs,
                                      "kind": "monitor" if args.monitor_binary else "control-center", "compositor_log":compositor_log, "runs": runs}, indent=2))
    print(args.output)


if __name__ == "__main__":
    main()
