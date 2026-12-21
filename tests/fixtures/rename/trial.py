"""Records what Hangar 0.6.2 and a background program of an old version do.

Runs inside the sandbox of sandbox.sb, started by scripts/try-rename.sh:

    trial.py <root> <version> <old program> <window test> <out folder> [ends]

With "ends", only how the programs of the tabs end is recorded.
"""

import base64
import ctypes
import importlib.util
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
PYTHON = sys.executable
WINDOW_SECONDS = 8
ROOT, VERSION, PROGRAM, WINDOW, OUT = sys.argv[1:6]
ONLY = sys.argv[6] if len(sys.argv) > 6 else "all"
FILE = "home/Library/Application Support/hangar/workspaces.json"
started = []


def below_root(path):
    """The guard: nothing outside the trial folder is given to a program."""
    real = os.path.realpath(path)
    if not real.startswith(ROOT + os.sep):
        sys.exit(f"guard: {path} is not below {ROOT}")
    return real


def sweep_trial(folder=None):
    """Ends what still works in the trial folder, or in one folder of it: the
    programs of the tabs, also those that left their parent."""
    spec = importlib.util.spec_from_file_location("sweep", HERE + "/sweep.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.sweep(below_root(folder) if folder else ROOT)


def environment(case):
    home = below_root(case + "/home")
    return {
        "HOME": home,
        "TMPDIR": below_root(case + "/tmp"),
        "PATH": "/usr/bin:/bin",
        "SHELL": "/bin/sh",
        "HANGAR_PTY_SOCKET": below_root(case + "/p.sock"),
        "HANGAR_SOCKET": below_root(case + "/c.sock"),
        "TRIAL_CASE": below_root(case),
        "TRIAL_SECONDS": str(WINDOW_SECONDS),
    }


def request(case, message, timeout=10):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(timeout)
        client.connect(below_root(case + "/p.sock"))
        client.sendall(json.dumps(message).encode() + b"\n")
        line = client.makefile("rb").readline()
    return json.loads(line)


class BsdInfo(ctypes.Structure):
    """`struct proc_bsdinfo` of <sys/proc_info.h>: the process table as a
    program reads it with libproc."""

    _fields_ = [(n, ctypes.c_uint32) for n in (
        "flags", "status", "xstatus", "pid", "ppid", "uid", "gid", "ruid",
        "rgid", "svuid", "svgid", "rfu_1")] + [
        ("comm", ctypes.c_char * 16), ("name", ctypes.c_char * 32),
        ("nfiles", ctypes.c_uint32), ("pgid", ctypes.c_uint32),
        ("pjobc", ctypes.c_uint32), ("tdev", ctypes.c_uint32),
        ("tpgid", ctypes.c_uint32), ("nice", ctypes.c_int32),
        ("start_sec", ctypes.c_uint64), ("start_usec", ctypes.c_uint64)]


LIBPROC = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
NO_TERMINAL = 0xFFFFFFFF


def info(pid):
    """ppid, pgid, terminal and foreground group of `pid`, or None."""
    data = BsdInfo()
    size = ctypes.sizeof(data)
    if LIBPROC.proc_pidinfo(pid, 3, ctypes.c_uint64(0), ctypes.byref(data),
                            size) != size:
        return None
    return {"pid": data.pid, "ppid": data.ppid, "pgid": data.pgid,
            "sid": os.getsid(pid), "tpgid": data.tpgid,
            "tty": None if data.tdev == NO_TERMINAL else data.tdev,
            "comm": data.comm.decode()}


def group_members(group):
    members = (ctypes.c_int * 64)()
    count = LIBPROC.proc_listpgrppids(group, members, ctypes.sizeof(members))
    return sorted(m for m in members[:max(count, 0)] if m > 0)


def spawn(case, name, program, args, more=()):
    base = os.path.basename(program)
    if base == "rush" or base.startswith("rush-"):
        sys.exit(f"guard: {program} would reach the fixed rush folder")
    env = environment(case)
    return request(case, {"op": "spawn_session", "request": {
        "workspace": name, "fallback": False, "options": {
            "program": program, "args": args, "cwd": env["HOME"],
            "env": [["HOME", env["HOME"]],
                    ["PATH", case + "/bin:/usr/bin:/bin"],
                    ["PS1", "$ "], ["STANDIN_LOG", case + "/starts.log"],
                    *more],
            "inherit_env": False, "columns": 80, "rows": 24,
            "scrollback": 100, "colors": None, "hangup_grace_ms": 500}}})


def start_daemon(case):
    log = open(below_root(case) + "/daemon.log", "ab")
    daemon = subprocess.Popen(
        [PROGRAM, "daemon", "serve", "--socket", case + "/p.sock"],
        env=environment(case), cwd=case, stdin=subprocess.DEVNULL,
        stdout=log, stderr=log)
    started.append(daemon)
    end = time.monotonic() + 10
    while True:
        try:
            request(case, {"op": "hello", "client_protocol": 1})
            return daemon
        except OSError:
            if time.monotonic() > end or daemon.poll() is not None:
                sys.exit(f"the program of {VERSION} did not start in {case}")
            time.sleep(0.02)


def stop_daemon(case, daemon):
    if daemon.poll() is None:
        request(case, {"op": "shutdown"})
    daemon.wait(timeout=15)


def run_window(case):
    with open(case + "/window.log", "ab") as log:
        done = subprocess.run(
            [WINDOW, "record_window", "--exact", "--nocapture"],
            env=environment(case), cwd=case, stdin=subprocess.DEVNULL,
            stdout=log, stderr=log, timeout=120)
    if done.returncode:
        sys.exit(f"the window failed, see {case}/window.log")


def make_case(name):
    case = os.path.join(ROOT, name)
    for folder in ("home/Library/Application Support/hangar", "tmp", "bin"):
        os.makedirs(os.path.join(case, folder))
    shutil.copy(os.path.join(HERE, "claude"), case + "/bin/claude")
    with open(os.path.join(HERE, "workspaces-v1.json")) as file:
        document = json.loads(file.read().replace("@ROOT@", case))
    for workspace in document["workspaces"]:
        for tab in workspace["tabs"]:
            os.makedirs(tab["folder"], exist_ok=True)
    with open(os.path.join(case, FILE), "w") as file:
        json.dump(document, file, indent=2)
    return case


def starts(case):
    try:
        with open(case + "/starts.log") as file:
            return [json.loads(line) for line in file]
    except FileNotFoundError:
        return []


def content(path):
    try:
        with open(path) as file:
            return json.load(file)
    except FileNotFoundError:
        return None


def summary(document):
    if document is None:
        return None
    tabs = [t for w in document["workspaces"] for t in w["tabs"]]
    return {
        "version": document["version"],
        "workspaces": len(document["workspaces"]),
        "tabs": len(tabs),
        "pinned_tabs": sum(t.get("pinned", False) for t in tabs),
        "pinned_workspaces": sum(
            w.get("pinned", False) for w in document["workspaces"]),
        "claude_ids": sum("claude_session_id" in t for t in tabs),
        "tab_settings": sum("features" in t for t in tabs),
    }


def record(name, value, case):
    text = json.dumps(value, indent=2, sort_keys=True)
    text = text.replace(case, "@CASE@").replace(ROOT, "@ROOT@")
    with open(os.path.join(OUT, name + ".json"), "w") as file:
        file.write(text + "\n")


def old_file(name, daemon_runs, state):
    """One field of the table "Why the old file is set aside"."""
    case = make_case(name)
    path = os.path.join(case, FILE)
    daemon = start_daemon(case)
    run_window(case)
    before = content(path)
    first = starts(case)
    status_before = request(case, {"op": "status"})
    if not daemon_runs:
        stop_daemon(case, daemon)
    if state == "set-aside":
        os.rename(path, path + ".moved-to-rusterm")
    elif state == "missing":
        os.unlink(path)
    if not daemon_runs:
        daemon = start_daemon(case)
    run_window(case)
    after = content(path)
    status_after = request(case, {"op": "status"})
    typed = [s["resume"] for s in starts(case)[len(first):] if s["resume"]]
    saved = {t.get("claude_session_id") for w in before["workspaces"]
             for t in w["tabs"]} - {None}
    stop_daemon(case, daemon)
    result = {
        "daemon": VERSION, "daemon_runs": daemon_runs, "old_file": state,
        "resume_typed": len(typed),
        "resume_typed_for_saved_ids": len(saved & set(typed)),
        "resume_typed_twice": len(typed) - len(set(typed)),
        "first_window_resumes": len(first),
        "sessions_before": len(status_before["sessions"]),
        "sessions_after": len(status_after["sessions"]),
        "file_before": summary(before),
        "file_after": summary(after),
        "data_folder_after": sorted(os.listdir(os.path.dirname(path))),
    }
    record(f"{name}", result, case)
    record(f"{name}-file-after", after, case)
    if daemon_runs and state == "in-place":
        record("status-with-tabs", status_before, case)
    print(json.dumps(result), flush=True)


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def read_pid(path):
    end = time.monotonic() + 10
    while True:
        try:
            with open(path) as file:
                return int(file.read())
        except (FileNotFoundError, ValueError):
            if time.monotonic() > end:
                sys.exit(f"no process id in {path}")
            time.sleep(0.02)


DETACH = """
import os, sys, time
if os.fork() == 0:
    os.setsid()
    null = os.open(os.devnull, os.O_RDWR)
    for n in (0, 1, 2):
        os.dup2(null, n)
    if os.fork() == 0:
        open(sys.argv[1], "w").write(str(os.getpid()))
        time.sleep(600)
    os._exit(0)
os.wait()
"""


def ready_programs(case, names):
    """One tab for each of these programs, and the process id to watch."""
    detach = case + "/detach.py"
    with open(detach, "w") as file:
        file.write(DETACH)
    programs = {
        "plain": "echo $$ > {f}; exec /bin/sleep 600",
        "ignores_sighup": "trap '' HUP; echo $$ > {f}; exec /bin/sleep 600",
        "foreground_job":
            "set -m; /bin/sh -c 'echo $$ > {f}; exec /bin/sleep 600'; true",
        "foreground_job_ignores_sighup":
            "set -m; /bin/sh -c 'trap \"\" HUP; echo $$ > {f}; "
            "exec /bin/sleep 600'; true",
        "background_job": "set -m; /bin/sleep 600 & echo $! > {f}; wait",
        "background_job_ignores_sighup":
            "set -m; (trap '' HUP; exec /bin/sleep 600) & echo $! > {f}; wait",
        "own_session_no_terminal":
            f"{PYTHON} -I -B {detach} {{f}}; exec /bin/sleep 600",
    }
    pids, sessions = {}, {}
    for name in names or programs:
        path = f"{case}/{name}.pid"
        reply = spawn(case, name, "/bin/sh",
                      ["-c", programs[name].replace("{f}", path)])
        if reply["kind"] != "session_spawned":
            sys.exit(f"spawn failed: {reply}")
        sessions[name] = reply["session"]["id"]
        pids[name] = read_pid(path)
    time.sleep(0.3)
    return pids, sessions, reply


def watch(pids, others=()):
    """Milliseconds from now until each process and thing is gone."""
    begin = time.monotonic()
    checks = dict(others)
    checks.update({n: (lambda p=p: not alive(p)) for n, p in pids.items()})
    gone = {}
    while time.monotonic() - begin < 10 and len(gone) < len(checks):
        for name, is_gone in checks.items():
            if name not in gone and is_gone():
                gone[name] = round((time.monotonic() - begin) * 1000, 1)
        time.sleep(0.001)
    lives_on = [name for name, pid in pids.items() if alive(pid)]
    survivors = {name: info(pids[name]) for name in lives_on}
    for name in lives_on:
        os.kill(pids[name], signal.SIGKILL)
    return {"gone_after_ms": gone, "lives_on_after_10s": lives_on,
            "survivors": survivors}


def shutdown(how):
    """The answers to Status and Shutdown, and how long what takes to end.
    `how` is the request "shutdown" or the signal "sigterm"."""
    case = make_case(f"{VERSION}-{how}")
    daemon = start_daemon(case)
    record("status-empty", request(case, {"op": "status"}), case)
    pids, _, reply = ready_programs(case, None)
    groups = {name: os.getpgid(pid) == pid for name, pid in pids.items()}
    before = {name: info(pid) for name, pid in pids.items()}
    record("spawned", reply, case)
    sock = case + "/p.sock"
    result = {"daemon": VERSION, "stopped_by": how,
              "leads_its_own_group": groups, "before": before}
    if how == "shutdown":
        begin = time.monotonic()
        result["shutdown_answer"] = request(case, {"op": "shutdown"})
        result["answered_after_ms"] = round(
            (time.monotonic() - begin) * 1000, 1)
    else:
        daemon.send_signal(signal.SIGTERM)
    result.update(watch(pids, {
        "socket": lambda: not os.path.exists(sock),
        "daemon": lambda: daemon.poll() is not None}.items()))
    record(f"{VERSION}-{how}", result, case)
    print(json.dumps(result), flush=True)


def close_tabs():
    """The same programs, ended one by one while the program goes on. This
    shows that the sandbox does not hold back any of the signals."""
    case = make_case(f"{VERSION}-close")
    daemon = start_daemon(case)
    names = ["plain", "ignores_sighup", "foreground_job_ignores_sighup"]
    pids, sessions, _ = ready_programs(case, names)
    result = {"daemon": VERSION, "stopped_by": "close_session"}
    for name in names:
        request(case, {"op": "close_session", "id": sessions[name]})
        result[name] = watch({name: pids[name]})
    stop_daemon(case, daemon)
    record(f"{VERSION}-close", result, case)
    print(json.dumps(result), flush=True)


def type_line(case, session, line):
    request(case, {"op": "write_user", "id": session,
                   "bytes_b64": base64.b64encode(
                       (line + "\r").encode()).decode()})


def wait_for(what, done, seconds=10):
    end = time.monotonic() + seconds
    while not done():
        if time.monotonic() > end:
            sys.exit(f"no {what}")
        time.sleep(0.02)


def foreground(case, name, line, members, program="/bin/sh", args=("-i",)):
    """A tab with `program`, `line` typed into it, and what the process table
    says about its terminal, read many times."""
    reply = spawn(case, name, program, list(args))
    session, tab = reply["session"]["id"], reply["session"]["pid"]
    if line:
        type_line(case, session, line)
    # The foreground group settles when the job has all its processes.
    wait_for(f"foreground of {name}", lambda: info(tab) is not None and (
        len(group_members(info(tab)["tpgid"])) == members
        and (info(tab)["tpgid"] != info(tab)["pgid"]) == bool(
            line and not line.endswith("&"))))
    time.sleep(0.5)
    reads = [info(tab)["tpgid"] for _ in range(1000)]
    group = info(tab)["tpgid"]
    others = [info(p) for p in group_members(group)]
    return session, tab, {
        "typed": line, "tab_program": info(tab),
        "tpgid_reads": len(reads), "tpgid_values": sorted(set(reads)),
        "foreground_group": others,
        "tpgid_is_the_tab_group": group == info(tab)["pgid"],
        "all_on_the_tab_terminal": all(
            o["tty"] == info(tab)["tty"] for o in others),
    }


def foreground_groups():
    """Whether the foreground group of each tab can be read before a stop."""
    case = make_case(f"{VERSION}-groups")
    daemon = start_daemon(case)
    result = {"daemon": VERSION}
    for name, line, members in (
            ("at_the_prompt", "", 1),
            ("claude", "claude --resume 22222222-0000-4000-8000-000000000001",
             1),
            ("pipeline", "/bin/sleep 600 | /bin/cat", 2),
            ("shell_in_shell", "/bin/sh -i", 1),
            ("background_job_only", "/bin/sleep 600 &", 1)):
        result[name] = foreground(case, name, line, members)[2]
    result["program_without_shell"] = foreground(
        case, "program_without_shell", "", 1, "/bin/sleep", ("600",))[2]
    status = request(case, {"op": "status"})
    result["status_pid_is_the_tab_program"] = sorted(
        s["pid"] for s in status["sessions"]) == sorted(
        v["tab_program"]["pid"] for v in result.values()
        if isinstance(v, dict))
    left = [p["pid"] for v in result.values() if isinstance(v, dict)
            for p in v["foreground_group"]]
    stop_daemon(case, daemon)
    for pid in left:
        if alive(pid):
            os.kill(pid, signal.SIGKILL)
    record(f"{VERSION}-groups", result, case)
    print(json.dumps({"daemon": VERSION, "tpgid_reads_stable": all(
        len(v["tpgid_values"]) == 1 for v in result.values()
        if isinstance(v, dict))}), flush=True)


def slow_claude():
    """A claude in the foreground of a shell that takes 2 seconds to save
    after SIGHUP."""
    result = {"daemon": VERSION, "saves_for_ms": 2000}
    for how in ("shutdown", "close_session"):
        case = make_case(f"{VERSION}-slow-{how}")
        os.makedirs(case + "/home/.standin")
        open(case + "/home/.standin/save_on_hangup", "w").close()
        daemon = start_daemon(case)
        session, tab, seen = foreground(
            case, "claude",
            "claude --resume 22222222-0000-4000-8000-000000000001", 1)
        claude = seen["foreground_group"][0]["pid"]
        saved = f"{case}/home/.standin/saved"
        if how == "shutdown":
            request(case, {"op": "shutdown"})
        else:
            request(case, {"op": "close_session", "id": session})
        ended = watch({"shell": tab, "claude": claude}, {
            "daemon": lambda: daemon.poll() is not None,
            "saved": lambda: os.path.exists(saved)}.items()
            if how == "shutdown" else
            {"saved": lambda: os.path.exists(saved)}.items())
        # A killed stand-in never saves: the wait ends after 10 seconds.
        ended["it_saved"] = os.path.exists(saved)
        result[how] = {"before": seen, **ended}
        stop_daemon(case, daemon)
    record(f"{VERSION}-slow-claude", result, case)
    print(json.dumps({"daemon": VERSION, **{
        how: {k: result[how][k] for k in ("gone_after_ms", "it_saved")}
        for how in ("shutdown", "close_session")}}), flush=True)


def stop(number, _):
    sys.exit(128 + number)


def main():
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, stop)
    try:
        shutdown("shutdown")
        shutdown("sigterm")
        close_tabs()
        foreground_groups()
        slow_claude()
        if ONLY == "ends":
            return
        for runs, word in ((True, "runs"), (False, "stopped")):
            for state in ("in-place", "set-aside", "missing"):
                old_file(f"{VERSION}-daemon-{word}-file-{state}", runs, state)
    finally:
        for daemon in started:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=15)
        sweep_trial()


if __name__ == "__main__":
    main()
