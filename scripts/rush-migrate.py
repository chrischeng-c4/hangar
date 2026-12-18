"""First upgrade only. Back up a legacy daemon without ever sending a signal."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time


def status(runtime):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(runtime / "rpc.sock"))
        client.sendall(b'{"op":"status"}\n')
        with client.makefile("rb") as stream:
            state = json.loads(stream.readline(2**22))
    if not state.get("ok") or not state.get("daemon_pid") or "build" in state:
        raise SystemExit("Expected a running legacy Rush daemon")
    if state["gate_active"] or state["gate_queued"] or any(
        s["active_cmds"] for s in state["sessions"]
    ):
        raise SystemExit("Busy. Wait for commands and gate users to finish.")
    return state


def migrate(args):
    runtime, store = args.runtime, args.store
    if runtime.is_symlink() or runtime.stat().st_uid != os.getuid():
        raise SystemExit("Invalid runtime owner")
    store.mkdir(mode=0o700, parents=True, exist_ok=True)
    if store.is_symlink() or store.stat().st_uid != os.getuid() or store.stat().st_mode & 0o077:
        raise SystemExit("Expected a private state directory")
    if any((store / name).exists() for name in ("state.json", "state.previous.json")):
        raise SystemExit("Already migrated. Refusing to replace persistent state.")
    legacy = store / "legacy.json"
    if args.start:
        backup = json.loads(legacy.read_text())
        with (runtime / "daemon.lock").open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            final = json.loads((runtime / "stats.json").read_text())
            if any(backup[k] != final[k] for k in ("daemon_pid", "total_calls", "gate_limit")):
                raise SystemExit("The old daemon changed after backup. Inspect the final snapshot.")
        info = json.loads(subprocess.check_output([args.rush, "--version", "--json"]))
        if info["protocol_version"] != 2 or info["dirty"]:
            raise SystemExit("Expected a clean Rush v2 protocol build")
        child = subprocess.Popen(
            [args.rush, "--daemon", "--dir", runtime, "--state-dir", store],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        for _ in range(100):
            if child.poll() is not None:
                break
            state = json.loads((runtime / "stats.json").read_text())
            if (state.get("daemon_pid") == child.pid and state.get("state_ok")
                    and state.get("legacy") and state.get("build") == info):
                print("Restored legacy counters. New Rush daemon PID", child.pid)
                return
            time.sleep(.05)
        raise SystemExit("Could not verify startup. Check rush stats before retrying.")
    first = status(runtime)
    for _ in range(20):
        time.sleep(.5)
        last = status(runtime)
        if any(first[k] != last[k] for k in ("daemon_pid", "total_calls", "gate_limit")):
            raise SystemExit("Activity detected. Retry when idle.")
    with tempfile.NamedTemporaryFile(dir=store, mode="w", delete=False) as f:
        json.dump(last, f)
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, legacy)
    print("Saved", legacy, "for PID", last["daemon_pid"])
    print("Check for outstanding HTTP operations. Stop only the verified legacy Rush daemon manually.")
    print("Then run this tool again with --start. Never stop hangard.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime", type=Path, default=Path(f"/tmp/hangar-rush-{os.getuid()}"))
    parser.add_argument("--store", type=Path, default=Path.home()/"Library/Application Support/Rush/hangar")
    parser.add_argument("--rush", type=Path, default=Path.home()/".local/bin/rush")
    parser.add_argument("--start", action="store_true")
    migrate(parser.parse_args())
