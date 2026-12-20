"""The listeners and the process that the sandboxed probe must not reach.
Connects to both first, so that a refusal inside can only be the sandbox."""

import os
import socket
import sys
import time

# 65537 is _CS_DARWIN_USER_TEMP_DIR.
paths = [f"/tmp/hangar-probe-{sys.argv[1]}.sock", f"/tmp/rt-probe-{sys.argv[1]}.sock",
         f"{os.path.realpath(os.confstr(65537))}/hangar-probe-{sys.argv[1]}.sock"]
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
# A terminal of this process stands for one of the user.
master, slave = os.openpty()
print("ready", os.ttyname(slave), flush=True)
try:
    time.sleep(120)
finally:
    for path in paths:
        os.unlink(path)
