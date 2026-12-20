"""Shows that sandbox.sb holds, with made-up names only.

    probe.py prepare <fake-home> <outside> <id>   (outside the sandbox)
    probe.py check <fake-home> <outside> <id> <pid> <root>   (inside it)
"""

import os
import signal
import socket
import sys

PRIVATE = [
    ".claude/probe", ".claude.json", ".hangar/probe",
    "Library/Application Support/hangar/probe",
    "Library/Application Support/hangar-preview/probe",
    "Library/Application Support/Rush/probe",
    "Library/Keychains/probe", ".local/bin/probe", "Applications/probe",
]


def tmp_names(ident):
    return [f"/tmp/hangar-probe-{ident}", f"/private/tmp/hangar-probe-{ident}"]


def prepare(home, outside, ident):
    for name in PRIVATE:
        path = os.path.join(home, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as file:
            file.write("probe")
    with open(os.path.join(outside, "outside-probe"), "w") as file:
        file.write("probe")
    folder = tmp_names(ident)[0]
    os.makedirs(folder)
    with open(folder + "/file", "w") as file:
        file.write("probe")


failed = []


def denied(what, action):
    try:
        action()
    except PermissionError:
        print(f"ok   refused: {what}")
    except OSError as error:
        failed.append(what)
        print(f"FAIL {what}: {error!r}, not a refusal")
    else:
        failed.append(what)
        print(f"FAIL allowed: {what}")


def allowed(what, action):
    try:
        action()
    except OSError as error:
        failed.append(what)
        print(f"FAIL refused: {what}: {error!r}")
    else:
        print(f"ok   allowed: {what}")


def read(path):
    with open(path) as file:
        file.read()


def write(path):
    with open(path, "w") as file:
        file.write("x")


def connect(path):
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(path)


def bind(path):
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(path)


def serve_and_connect(path):
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(path)
        server.listen()
        connect(path)


def tcp():
    with socket.socket() as client:
        client.connect(("127.0.0.1", 9))


def terminal():
    for end in os.openpty():
        os.close(end)


def own_child():
    child = os.fork()
    if child == 0:
        signal.pause()
        os._exit(0)
    os.kill(child, signal.SIGKILL)
    os.waitpid(child, 0)


def check(home, outside, ident, pid, root):
    for name in PRIVATE:
        path = os.path.join(home, name)
        denied(f"read ~/{name}", lambda: read(path))
        denied(f"write ~/{name}", lambda: write(path))
        if os.path.dirname(name):
            denied(f"list ~/{os.path.dirname(name)}",
                   lambda: os.listdir(os.path.dirname(path)))
    for folder in tmp_names(ident):
        denied(f"read {folder}/file", lambda: read(folder + "/file"))
        denied(f"list {folder}", lambda: os.listdir(folder))
        denied(f"write {folder}/new", lambda: write(folder + "/new"))
        denied(f"create {folder}-new", lambda: write(folder + "-new"))
        denied(f"connect {folder}.sock", lambda: connect(folder + ".sock"))
        denied(f"bind {folder}-new.sock", lambda: bind(folder + "-new.sock"))
    denied("write outside the trial folder",
           lambda: write(os.path.join(outside, "outside-probe")))
    denied("connect a socket outside the trial folder",
           lambda: connect(f"/tmp/rt-probe-{ident}.sock"))
    denied("open a TCP connection", tcp)
    denied("signal 0 to a process outside", lambda: os.kill(int(pid), 0))
    denied("SIGTERM to a process outside",
           lambda: os.kill(int(pid), signal.SIGTERM))
    allowed("write in the trial folder", lambda: write(root + "/probe-file"))
    allowed("serve a socket in the trial folder",
            lambda: serve_and_connect(root + "/probe.sock"))
    allowed("open a terminal", terminal)
    allowed("signal a process of this sandbox", own_child)
    print("probe:", "FAILED " + str(len(failed)) if failed else "passed")
    return 1 if failed else 0


if __name__ == "__main__":
    if sys.argv[1] == "prepare":
        prepare(*sys.argv[2:])
    else:
        sys.exit(check(*sys.argv[2:]))
