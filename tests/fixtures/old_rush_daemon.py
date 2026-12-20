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
server.settimeout(60)
note("started")
prepared = False
while True:
    client, _ = server.accept()
    with client:
        client.settimeout(5)
        line = client.makefile("rb").readline()
        if not line:
            continue
        request = json.loads(line)
        op = request["op"]
        note(op)
        reply = {"ok": True}
        if op == "status":
            time.sleep(config.get("delay", 0))
            reply.update(daemon_pid=claimed, gate_active=0, gate_queued=0, sessions=[])
            if config.get("protocol", 2) == 2:
                reply.update(build={"build_id": "x", "protocol_version": 2},
                             active_commands=0)
            if "import" in config:
                reply["import"] = config["import"]
            reply.update(config.get("status", {}))
        elif config.get("protocol", 2) != 2 or request.get("pid") != pid:
            reply["ok"] = False
        elif op == "prepare_upgrade":
            prepared = not config.get("busy_for_upgrade")
            reply["ok"] = prepared
        elif op == "shutdown_for_upgrade" and prepared:
            client.sendall(b'{"ok":true}\n')
            end("shutdown")
        try:
            client.sendall(json.dumps(reply).encode() + b"\n")
        except OSError:
            pass
