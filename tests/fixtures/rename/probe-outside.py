"""The listeners and the process that the sandboxed probe must not reach.
Connects to both first, so that a refusal inside can only be the sandbox."""

import os
import socket
import sys
import time

paths = [f"/tmp/hangar-probe-{sys.argv[1]}.sock", f"/tmp/rt-probe-{sys.argv[1]}.sock"]
servers = []
for path in paths:
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    server.listen(8)
    servers.append(server)
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(path)
    client, _ = server.accept()
    client.close()
print("ready", flush=True)
try:
    time.sleep(120)
finally:
    for path in paths:
        os.unlink(path)
