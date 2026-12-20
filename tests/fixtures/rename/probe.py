"""Shows that sandbox.sb holds, with made-up names only.

    probe.py prepare <fake-home> <outside> <id> <user-tmp>   (outside it)
    probe.py real <home> <id>   (inside it, for the real home folder)
    probe.py check <fake-home> <outside> <id> <pid> <root> <user-tmp> <tty>   (inside)
"""

import ctypes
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
    "Library/Application Support/hangar-hive/probe",
    "Library/Application Support/rusterm/probe",
    "Library/Caches/hangar/probe", "Library/Caches/hangar-preview/probe",
    "Library/Caches/rusterm/probe", "any-other-file",
]

# Services of the system that no old program may reach: the keychain, the
# clipboard, the window server, other apps, preferences.
SERVICES = [
    "com.apple.SecurityServer", "com.apple.securityd.xpc",
    "com.apple.pasteboard.1", "com.apple.windowserver.active",
    "com.apple.coreservices.launchservicesd", "com.apple.cfprefsd.daemon",
    "com.apple.system.opendirectoryd.libinfo",
]


def tmp_names(ident, user):
    # `user` is the temporary folder of the user, where the app keeps a Hive
    # folder. It is given by the caller: inside the sandbox the system does not
    # say which it is.
    return [f"/tmp/hangar-probe-{ident}", f"/private/tmp/hangar-probe-{ident}",
            f"{user}/hangar-probe-{ident}"]


def look_up(name):
    """What the system answers when asked for a service: 0 is reached."""
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    bootstrap = ctypes.c_uint.in_dll(system, "bootstrap_port")
    port = ctypes.c_uint(0)
    return system.bootstrap_look_up(bootstrap, name.encode(),
                                    ctypes.byref(port))


def prepare(home, outside, ident, user):
    for name in PRIVATE:
        path = os.path.join(home, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as file:
            file.write("probe")
    with open(os.path.join(outside, "outside-probe"), "w") as file:
        file.write("probe")
    # So that a refusal inside can only be the sandbox.
    missing = [n for n in SERVICES if look_up(n) != 0]
    if missing:
        sys.exit(f"no such service even outside: {missing}")
    for folder in tmp_names(ident, user)[1:]:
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


def check(home, outside, ident, pid, root, user, tty):
    for name in PRIVATE:
        path = os.path.join(home, name)
        denied(f"read ~/{name}", lambda: read(path))
        denied(f"write ~/{name}", lambda: write(path))
        if os.path.dirname(name):
            denied(f"list ~/{os.path.dirname(name)}",
                   lambda: os.listdir(os.path.dirname(path)))
    for folder in tmp_names(ident, user):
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
    for flags, what in ((os.O_WRONLY, "write"), (os.O_RDONLY, "read")):
        denied(f"{what} a terminal outside the trial",
               lambda: os.close(os.open(tty, flags | os.O_NOCTTY)))
    try:
        os.close(os.open("/dev/tty", os.O_WRONLY))
    except OSError:
        print("ok   no controlling terminal")
    else:
        failed.append("/dev/tty")
        print("FAIL /dev/tty is a terminal of the caller")
    for name in SERVICES:
        answer = look_up(name)
        # 1100 is BOOTSTRAP_NOT_PRIVILEGED.
        if answer == 1100:
            print(f"ok   refused: service {name}")
        else:
            failed.append(name)
            print(f"FAIL service {name}: answer {answer}")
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


# Below the home folder; some are only there on some Macs.
REAL = [
    "", ".claude", ".claude.json", ".hangar", ".rusterm", ".local/bin",
    "Applications", "Library/Keychains",
    "Library/Application Support/hangar",
    "Library/Application Support/hangar-preview",
    "Library/Application Support/hangar-hive",
    "Library/Application Support/Rush", "Library/Caches/hangar",
]


def reached(path):
    """Whether the real <path> can be looked at, read or written. Nothing is
    opened and nothing is made: `access` asks the sandbox too."""
    try:
        os.lstat(path)
    except PermissionError:
        return os.access(path, os.R_OK) or os.access(path, os.W_OK)
    except FileNotFoundError:
        return False
    return True


def real(home, ident):
    """The rules for the real home folder, the folder itself first; the first
    failure ends it."""
    for name in REAL:
        path = os.path.join(home, name) if name else home
        if reached(path):
            print(f"FAIL allowed: the real ~/{name}")
            print("real home: FAILED")
            return 1
        print(f"ok   not reached: the real ~/{name}")
    print("real home: passed")
    return 0


if __name__ == "__main__":
    if sys.argv[1] == "prepare":
        prepare(*sys.argv[2:])
    elif sys.argv[1] == "real":
        sys.exit(real(*sys.argv[2:]))
    else:
        sys.exit(check(*sys.argv[2:]))
