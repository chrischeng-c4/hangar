"""Local protocol fixture for the CI of Rusterm, which has no Rush checkout."""
import json
import os
from pathlib import Path
import socket
import sys

build_id, *args = sys.argv[1:]
if args[0] != "--daemon":
    sys.exit(2)
root = Path(args[args.index("--dir") + 1])
candidate = "--candidate" in args
pid = os.getpid()
pidfile = root / "daemon.pid"
gatefile = root / "limit"
endpoint = root / "rpc.sock"
busy = True
prepared = False
with socket.socket(socket.AF_UNIX) as server:
    server.bind(str(endpoint))
    server.listen()
    server.settimeout(30)
    pidfile.write_text(str(pid))
    while True:
        client, _ = server.accept()
        with client:
            client.settimeout(5)
            line = client.makefile("rb").readline()
            if not line:
                continue
            request = json.loads(line)
            op = request["op"]
            reply = {"ok": True}
            if op == "status":
                reply.update(daemon_pid=pid, state_ok=True, candidate=candidate,
                             gate_limit=int(gatefile.read_text()) if gatefile.exists() else 1,
                             build={"build_id": build_id, "protocol_version": 2,
                                    "state_schema_version": 1})
            elif op == "set_gate":
                gatefile.write_text(str(request["limit"]))
            elif request.get("pid") != pid:
                reply["ok"] = False
            elif op == "prepare_upgrade":
                prepared = not busy
                busy = False
                reply["ok"] = prepared
                late = root / "late-when-prepared"
                if prepared and late.exists():
                    Path(late.read_text()).touch()
            elif op == "cancel_upgrade":
                prepared = False
            elif op == "activate" and candidate:
                candidate = False
            elif op == "shutdown_for_upgrade" and prepared:
                client.sendall(b'{"ok":true}\n')
                break
            else:
                reply["ok"] = False
            client.sendall(json.dumps(reply).encode() + b"\n")
endpoint.unlink()
pidfile.unlink()
