"""What an old rush daemon does when the move stops it, and what rush 0.7.1
imports of it: `rush_trial.py <root> <version> <old rush> <new rush> <out>`.

Runs inside the sandbox. Every folder is below <root>, the daemons get their
folder with --dir, and only daemons that this script started get a signal."""

import fcntl
import hashlib
import json
import os
import signal
import socket
import subprocess
import sys
import time

ROOT, VERSION, OLD, NEW, OUT = sys.argv[1:6]
GATE_LIMIT = 7
CALLS = 5


def below_root(path):
    if not os.path.realpath(path).startswith(ROOT + os.sep):
        sys.exit(f"guard: {path} is not below {ROOT}")
    return path


def make_case(name):
    """A home folder with the runtime folders of the old and the new app."""
    home = below_root(f"{ROOT}/r/{VERSION}{name}")
    support = home + "/Library/Application Support"
    old, new = support + "/hangar/rush", support + "/rusterm/rush"
    for folder in (old, new):
        os.makedirs(folder, mode=0o700)
    return home, old, new


def environment(home):
    return {"HOME": home, "TMPDIR": home, "PATH": "/usr/bin:/bin",
            "SHELL": "/bin/sh"}


def request(folder, **message):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.connect(folder + "/rpc.sock")
        client.sendall((json.dumps(message) + "\n").encode())
        data = b""
        while not data.endswith(b"\n"):
            part = client.recv(65536)
            if not part:
                break
            data += part
    return json.loads(data)


def wait_for(what, done, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            found = done()
            if found:
                return found
        except (OSError, ValueError):
            pass
        time.sleep(0.02)
    sys.exit(f"did not happen: {what}")


DAEMONS = []


def start(binary, home, folder, *more):
    log = open(folder + "/trial.log", "ab")
    daemon = subprocess.Popen(
        [binary, "--daemon", "--dir", below_root(folder), *more],
        env=environment(home), cwd=home, stdin=subprocess.DEVNULL,
        stdout=log, stderr=log)
    DAEMONS.append(daemon)
    wait_for("status", lambda: request(folder, op="status"))
    return daemon


def stop(daemon):
    """SIGTERM, and how long it takes until the process is gone."""
    asked = time.monotonic()
    daemon.send_signal(signal.SIGTERM)
    daemon.wait(timeout=20)
    return round((time.monotonic() - asked) * 1000, 1)


def calls_of(status):
    return status.get("total_calls")


def work(home, folder):
    """Some commands of an agent, which the daemon counts, and a gate limit."""
    env = dict(environment(home), RUSH_DAEMON_DIR=folder,
               HANGAR_SESSION_ID="1", HANGAR_SOCKET=home + "/none.sock")
    for _ in range(CALLS):
        subprocess.run([OLD, "--agent-prefix", "echo counted"], env=env,
                       cwd=home, stdin=subprocess.DEVNULL, check=True,
                       capture_output=True, timeout=20)
    request(folder, op="set_gate", limit=GATE_LIMIT)
    return wait_for("the calls are counted",
                    lambda: calls_of(request(folder, op="status")) == CALLS
                    and request(folder, op="status"))


def lock_free(folder):
    with open(folder + "/daemon.lock", "rb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True


def peer_pid(folder):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.connect(folder + "/rpc.sock")
        # SOL_LOCAL, LOCAL_PEERPID.
        return client.getsockopt(0, 2)


def fingerprint(folder):
    """Each file of the old daemon's folder with its content, but the locks."""
    found = {}
    for base, _, names in os.walk(folder):
        for name in names:
            path = os.path.join(base, name)
            if name.endswith(".lock") or not os.path.isfile(path):
                continue
            with open(path, "rb") as file:
                found[os.path.relpath(path, folder)] = hashlib.sha256(
                    file.read()).hexdigest()
    return found


def imported(home, new, state):
    daemon = start(NEW, home, new, "--import-state", state)
    status = request(new, op="status")
    stop(daemon)
    return {"import": status.get("import"), "calls": calls_of(status),
            "gate_limit": status.get("gate_limit")}


def source_of(old):
    """Where the records of the old daemon are: its state folder, or, of a
    daemon that keeps only `stats.json`, its runtime folder."""
    state = old + "/state"
    if os.path.isdir(state):
        return state, "state folder"
    return old, "runtime folder"


def sigterm_and_import():
    home, old, new = make_case("s")
    daemon = start(OLD, home, old)
    status = work(home, old)
    source, kind = source_of(old)
    with open(old + "/daemon.pid") as file:
        pid_file = int(file.read())
    record = {
        "built_version": status.get("build", {}).get("version"),
        # A daemon of protocol 1 has no `build`.
        "protocol_version": status.get("build", {}).get("protocol_version"),
        "status_keys": sorted(status),
        "gate_limit_before": status.get("gate_limit"),
        "calls_before": calls_of(status),
        "peer_pid_is_daemon_pid": peer_pid(old) == status["daemon_pid"] == daemon.pid,
        "pid_file_is_daemon_pid": pid_file == status["daemon_pid"],
        "lock_held_while_running": not lock_free(old),
        "import_source": kind,
        "files_of_the_source": sorted(os.listdir(source)),
        "import_while_it_runs": imported(home, new, source),
    }
    record["sigterm"] = {"gone_after_ms": stop(daemon),
                         "lock_free": lock_free(old)}
    before = fingerprint(old)
    second = new[:-len("rush")] + "second"
    os.makedirs(second, mode=0o700)
    after = imported(home, second, source)
    after["source_unchanged"] = fingerprint(old) == before
    record["import_after_the_stop"] = after
    return record


def upgrade():
    home, old, _ = make_case("u")
    daemon = start(OLD, home, old)
    work(home, old)
    at_once = request(old, op="prepare_upgrade", pid=daemon.pid)
    time.sleep(11)
    prepare = request(old, op="prepare_upgrade", pid=daemon.pid)
    record = {"prepare_at_once": at_once, "prepare": prepare,
              "shutdown": None, "gone": False}
    if prepare.get("ok"):
        asked = time.monotonic()
        record["shutdown"] = request(old, op="shutdown_for_upgrade",
                                     pid=daemon.pid)
        daemon.wait(timeout=20)
        record["gone"] = True
        record["gone_after_ms"] = round((time.monotonic() - asked) * 1000, 1)
        record["lock_free"] = lock_free(old)
    else:
        stop(daemon)
    return record


def main():
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, lambda n, _: sys.exit(128 + n))
    try:
        record = {"version": VERSION, **sigterm_and_import(),
                  "upgrade": upgrade()}
    finally:
        for daemon in DAEMONS:
            if daemon.poll() is None:
                daemon.kill()
                daemon.wait()
    with open(below_root(f"{OUT}/{VERSION}.json"), "w") as file:
        json.dump(record, file, indent=1, sort_keys=True)
        file.write("\n")
    print(json.dumps(record, sort_keys=True))


main()
