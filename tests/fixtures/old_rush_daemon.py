"""Stand-in for a rush daemon, for the tests of src/old_rush.rs.

It does what the real one does as far as the move looks: it holds daemon.lock,
writes daemon.pid, answers on rpc.sock and ends on SIGTERM. `stand-in.json` in
its folder says how it differs, and `stand-in.log` records what it got.
"""
import fcntl
import json
import os
from pathlib import Path
import signal
import socket
import sys
import time

args = sys.argv[1:]
root = Path(args[args.index("--dir") + 1])
config_file = root / "stand-in.json"
config = json.loads(config_file.read_text()) if config_file.exists() else {}
log = root / "stand-in.log"


def note(line):
    with log.open("a") as out:
        out.write(line + "\n")


lock = open(root / "daemon.lock", "a")
try:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    sys.exit(0)
if "--import-state" in args:
    note("import-state " + args[args.index("--import-state") + 1])
pid = os.getpid()
claimed = config.get("claim_pid", pid)
(root / "daemon.pid").write_text(f"{config.get('pid_file', claimed)}\n")


def end(how):
    note(how)
    (root / "daemon.pid").unlink(missing_ok=True)
    (root / "rpc.sock").unlink(missing_ok=True)
    os._exit(0)


def term(*_):
    if config.get("ignore_term"):
        note("sigterm ignored")
    else:
        end("sigterm")


signal.signal(signal.SIGTERM, term)
server = socket.socket(socket.AF_UNIX)
(root / "rpc.sock").unlink(missing_ok=True)
server.bind(str(root / "rpc.sock"))
server.listen()
# A signal that arrives just before a blocking accept is handled only after
# it: wake up often.
server.settimeout(0.1)
until = time.monotonic() + 60
note("started")
prepared = False
refusals = 0
while time.monotonic() < until:
    try:
        client, _ = server.accept()
    except socket.timeout:
        continue
    with client:
        client.settimeout(5)
        line = client.makefile("rb").readline()
        if not line:
            continue
        request = json.loads(line)
        op = request["op"]
        note(op)
        reply = {"ok": True}
        protocol = config.get("protocol", 1)
        if op == "status":
            time.sleep(config.get("delay", 0))
            # The fields of a daemon of protocol 1: no build, no active_commands.
            reply.update(daemon_pid=claimed, uptime_secs=1, total_calls=3,
                         gate_limit=6, gate_active=0, gate_queued=0,
                         total_gate_wait_us=0, top_forms=[], top_fallbacks=[],
                         sessions=[{"id": "1", "active_cmds": 0, "total_calls": 3,
                                    "debug_trace": False}])
            if protocol == 2:
                reply.update(build={"build_id": "x", "protocol_version": 2},
                             active_commands=0, http_pending=0)
            if "import" in config:
                reply["import"] = config["import"]
            reply.update(config.get("status", {}))
            if refusals:
                reply.update(config.get("status_after_refusal", {}))
        elif protocol != 2:
            reply = {"ok": False, "error": "unknown op"}
        elif request.get("pid") != pid:
            reply["ok"] = False
        elif op == "prepare_upgrade":
            # "busy" is how many times it is not idle yet; -1 is for ever.
            busy = config.get("busy", 0)
            if "refusal" in config or busy < 0 or refusals < busy:
                reply = {"ok": False, "error": config.get("refusal", "busy")}
                refusals += 1
            else:
                prepared = True
        elif op == "cancel_upgrade":
            prepared = False
        elif op == "shutdown_for_upgrade" and "shutdown_refusal" in config:
            reply = {"ok": False, "error": config["shutdown_refusal"]}
            refusals += 1
        elif op == "shutdown_for_upgrade" and prepared:
            client.sendall(b'{"ok":true}\n')
            end("shutdown")
        try:
            client.sendall(json.dumps(reply).encode() + b"\n")
        except OSError:
            pass
